package com.kukuvm.remote.agent

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.Image
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Foreground MediaProjection service for low-latency RGBA frame capture + mandatory anti-spy notice.
 *
 * Displays a persistent non-dismissible notification while any controller is viewing or controlling
 * the phone, featuring an explicit one-tap **Stop Remote Control** action.
 */
class KukuMediaProjectionService : Service() {

    private var projection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var imageReader: ImageReader? = null
    private var captureThread: HandlerThread? = null
    private var captureHandler: Handler? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP_CAPTURE -> {
                KukuAccessibilityService.triggerEmergencyDisconnect("notification_stop_button")
                stopCaptureInternal()
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_START_CAPTURE -> {
                ensureNotificationChannel()
                startForeground(NOTIFICATION_ID, buildAntiSpyNotification(peerLabel = intent.getStringExtra(EXTRA_PEER_LABEL)))

                val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, Int.MIN_VALUE)
                val dataIntent: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(EXTRA_DATA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(EXTRA_DATA_INTENT)
                }
                val width = intent.getIntExtra(EXTRA_WIDTH, 1080).coerceIn(360, 2160)
                val height = intent.getIntExtra(EXTRA_HEIGHT, 2400).coerceIn(640, 3840)
                val dpi = intent.getIntExtra(EXTRA_DPI, 320).coerceIn(120, 640)

                if (resultCode != Int.MIN_VALUE && dataIntent != null) {
                    startCaptureInternal(resultCode, dataIntent, width, height, dpi)
                }
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        stopCaptureInternal()
        super.onDestroy()
    }

    private fun startCaptureInternal(
        resultCode: Int,
        dataIntent: Intent,
        width: Int,
        height: Int,
        dpi: Int,
    ) {
        stopCaptureInternal()
        val manager = getSystemService(MediaProjectionManager::class.java) ?: return
        val mediaProjection = manager.getMediaProjection(resultCode, dataIntent) ?: return
        val thread = HandlerThread("kuku-media-projection").apply { start() }
        val handler = Handler(thread.looper)

        val reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 2)
        reader.setOnImageAvailableListener({ r ->
            var image: Image? = null
            try {
                image = r.acquireLatestImage() ?: return@setOnImageAvailableListener
                extractLatestFrame(image, width, height)
            } finally {
                image?.close()
            }
        }, handler)

        mediaProjection.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                KukuAccessibilityService.triggerEmergencyDisconnect("media_projection_stopped")
                stopSelf()
            }
        }, handler)

        val display = mediaProjection.createVirtualDisplay(
            "kuku-remote-capture",
            width,
            height,
            dpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
            reader.surface,
            null,
            handler,
        )

        projection = mediaProjection
        virtualDisplay = display
        imageReader = reader
        captureThread = thread
        captureHandler = handler
        capturing.set(true)
    }

    private fun stopCaptureInternal() {
        capturing.set(false)
        virtualDisplay?.release()
        virtualDisplay = null
        imageReader?.close()
        imageReader = null
        projection?.stop()
        projection = null
        captureThread?.quitSafely()
        captureThread = null
        captureHandler = null
    }

    private fun extractLatestFrame(image: Image, width: Int, height: Int) {
        val plane = image.planes.firstOrNull() ?: return
        val buffer: ByteBuffer = plane.buffer
        val pixelStride = plane.pixelStride
        val rowStride = plane.rowStride
        val expectedRowBytes = width * pixelStride
        val rgba = ByteArray(width * height * 4)

        if (rowStride == expectedRowBytes && pixelStride == 4) {
            buffer.get(rgba, 0, rgba.size)
        } else {
            val rowScratch = ByteArray(rowStride)
            for (row in 0 until height) {
                val copyLen = minOf(rowStride, buffer.remaining())
                buffer.get(rowScratch, 0, copyLen)
                System.arraycopy(rowScratch, 0, rgba, row * width * 4, minOf(width * 4, copyLen))
            }
        }

        synchronized(frameLock) {
            latestRgbaFrame = rgba
            latestWidth = width
            latestHeight = height
            frameSequence.incrementAndGet()
        }
    }

    private fun ensureNotificationChannel() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            "KuKu Remote Host Session",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Visible security warning whenever a remote controller views or controls this device"
            setShowBadge(true)
        }
        manager.createNotificationChannel(channel)
    }

    private fun buildAntiSpyNotification(peerLabel: String?): Notification {
        val stopIntent = Intent(this, KukuMediaProjectionService::class.java).apply {
            action = ACTION_STOP_CAPTURE
        }
        val stopPending = PendingIntent.getService(
            this,
            901,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val peerText = peerLabel?.takeIf { it.isNotBlank() } ?: "Same-account KuKu Controller"
        return Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("KuKu Remote Control Active")
            .setContentText("Controlled by $peerText. Tap Stop or double-press Vol-Down to cut off.")
            .setSmallIcon(android.R.drawable.ic_menu_view)
            .setOngoing(true)
            .addAction(
                Notification.Action.Builder(
                    null,
                    "Stop Remote Control",
                    stopPending,
                ).build(),
            )
            .build()
    }

    companion object {
        const val ACTION_START_CAPTURE = "com.kukuvm.remote.agent.START_CAPTURE"
        const val ACTION_START = ACTION_START_CAPTURE
        const val ACTION_STOP_CAPTURE = "com.kukuvm.remote.agent.STOP_CAPTURE"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_DATA_INTENT = "data_intent"
        const val EXTRA_RESULT_DATA = EXTRA_DATA_INTENT
        const val EXTRA_WIDTH = "width"
        const val EXTRA_HEIGHT = "height"
        const val EXTRA_DPI = "dpi"
        const val EXTRA_PEER_LABEL = "peer_label"

        private const val CHANNEL_ID = "kuku_remote_host_security"
        private const val NOTIFICATION_ID = 4401

        private val capturing = AtomicBoolean(false)
        private val frameLock = Any()
        private val frameSequence = AtomicLong(0L)

        @Volatile
        private var latestRgbaFrame: ByteArray? = null

        @Volatile
        private var latestWidth: Int = 0

        @Volatile
        private var latestHeight: Int = 0

        fun isCapturing(): Boolean = capturing.get()

        fun latestFrameSeq(): Long = frameSequence.get()

        fun snapshotLatestFrame(): Triple<ByteArray, Int, Int>? = synchronized(frameLock) {
            val bytes = latestRgbaFrame ?: return null
            Triple(bytes.copyOf(), latestWidth, latestHeight)
        }

        fun requestStop(context: Context) {
            context.startService(
                Intent(context, KukuMediaProjectionService::class.java).apply {
                    action = ACTION_STOP_CAPTURE
                },
            )
        }
    }
}
