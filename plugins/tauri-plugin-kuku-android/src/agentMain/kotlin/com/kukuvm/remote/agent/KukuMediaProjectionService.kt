package com.kukuvm.remote.agent

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.Image
import android.media.ImageReader
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.PowerManager
import android.os.Process
import android.view.Display
import android.view.Surface
import android.view.WindowManager
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Encoded H.264 / HEVC Annex-B access unit produced by Android hardware [MediaCodec].
 */
data class EncodedAndroidH264Frame(
    val seq: Long,
    val width: Int,
    val height: Int,
    val keyframe: Boolean,
    val isHevc: Boolean,
    val annexB: ByteArray,
)

/**
 * Foreground MediaProjection service for low-latency screen capture + mandatory anti-spy notice.
 *
 * Dual-mode architecture (inspired by RustDesk's `MediaCodec` Android host):
 * - **H.264 Hardware Mode (default)**: `VirtualDisplay` renders directly onto
 *   `MediaCodec.createInputSurface()` (`video/avc`, `COLOR_FormatSurface`, low latency, zero CPU
 *   pixel readback) producing 3–25 KB Annex-B NALUs with cached SPS+PPS prepended to every IDR.
 *   Used by Android-to-Android (`KuKu Remote` -> `KuKu Remote`) and Apple (`macOS`/`iOS` WebCodecs)
 *   controllers at up to 60 FPS even over 4G Relay.
 * - **RGBA Fallback Mode**: Hot-swaps `VirtualDisplay.setSurface(imageReader.surface)` without
 *   re-prompting MediaProjection permission when a non-H.264 client (e.g. `KuKuVM.app`
 *   `RemotePhoneVmControl`) or thumbnail request needs raw RGBA pixels.
 */
class KukuMediaProjectionService : Service() {

    private var projection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var imageReader: ImageReader? = null
    private var mediaCodec: MediaCodec? = null
    private var codecInputSurface: Surface? = null
    private var captureThread: HandlerThread? = null
    private var captureHandler: Handler? = null
    private var encoderDrainThread: Thread? = null
    private var audioRecord: AudioRecord? = null
    private var audioCaptureThread: Thread? = null
    private var displayListener: DisplayManager.DisplayListener? = null

    @Volatile
    private var currentWidth: Int = 720

    @Volatile
    private var currentHeight: Int = 1280

    @Volatile
    private var currentDpi: Int = 320

    @Volatile
    private var cachedSpsPps: ByteArray? = null

    private val runningEncoder = AtomicBoolean(false)

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_DISCONNECT_SESSIONS -> {
                KukuAccessibilityService.triggerEmergencyDisconnect("notification_disconnect")
                updateNoticeInternal(0, "", "")
                return START_NOT_STICKY
            }

            ACTION_STOP_CAPTURE -> {
                KukuAccessibilityService.triggerEmergencyDisconnect("notification_stop_button")
                stopCaptureInternal()
                stopSelf()
                return START_NOT_STICKY
            }

            ACTION_START_CAPTURE -> {
                ensureNotificationChannel()
                val notice = buildAntiSpyNotification(
                    activeCount = 0,
                    peerLabel = intent.getStringExtra(EXTRA_PEER_LABEL),
                    activityLabel = null,
                )
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    startForeground(
                        NOTIFICATION_ID,
                        notice,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION,
                    )
                } else {
                    startForeground(NOTIFICATION_ID, notice)
                }

                val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, Int.MIN_VALUE)
                val dataIntent: Intent? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(EXTRA_DATA_INTENT, Intent::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(EXTRA_DATA_INTENT)
                }
                val dm = resources.displayMetrics
                val defaultW = (dm.widthPixels.coerceAtLeast(360)) and -2
                val defaultH = (dm.heightPixels.coerceAtLeast(640)) and -2
                val defaultDpi = dm.densityDpi.coerceAtLeast(160)
                val width = (intent.getIntExtra(EXTRA_WIDTH, defaultW).coerceIn(320, 4096)) and -2
                val height = (intent.getIntExtra(EXTRA_HEIGHT, defaultH).coerceIn(320, 4096)) and -2
                val dpi = intent.getIntExtra(EXTRA_DPI, defaultDpi).coerceIn(120, 640)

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
        val thread = HandlerThread("kuku-media-projection", Process.THREAD_PRIORITY_DISPLAY).apply { start() }
        val handler = Handler(thread.looper)

        currentWidth = width and -2
        currentHeight = height and -2
        currentDpi = dpi
        projection = mediaProjection
        captureThread = thread
        captureHandler = handler
        activeService = this

        mediaProjection.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() {
                KukuAccessibilityService.triggerEmergencyDisconnect("media_projection_stopped")
                stopSelf()
            }
        }, handler)

        val surface = setupActiveCaptureSurface(currentWidth, currentHeight, preferH264.get())
            ?: return

        val display = mediaProjection.createVirtualDisplay(
            "kuku-remote-capture",
            currentWidth,
            currentHeight,
            currentDpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
            surface,
            null,
            handler,
        )
        virtualDisplay = display
        capturing.set(true)
        pushNativeAgentStatus(true)
        registerDisplayRotationWatcher(handler)
        startInternalAudioPlaybackCapture(mediaProjection)
    }

    private fun pushNativeAgentStatus(isCapturingNow: Boolean) {
        val pm = getSystemService(Context.POWER_SERVICE) as? PowerManager
        val bm = getSystemService(Context.BATTERY_SERVICE) as? BatteryManager
        val batteryPct = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
            ?.takeIf { it in 0..100 } ?: -1
        KukuNativeBridge.onAgentStatus(
            capturing = isCapturingNow,
            a11yGranted = KukuAccessibilityService.isConnected() || KukuAccessibilityService.instance != null,
            screenOff = pm?.isInteractive == false,
            batteryPercent = batteryPct,
            charging = bm?.isCharging == true,
        )
    }

    private fun startInternalAudioPlaybackCapture(mediaProjection: MediaProjection) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            return
        }
        runCatching {
            val pbCfg = AudioPlaybackCaptureConfiguration.Builder(mediaProjection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .excludeUid(Process.myUid())
                .build()
            val fmt = AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(24000)
                .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
                .build()
            val minBuf = AudioRecord.getMinBufferSize(
                24000,
                AudioFormat.CHANNEL_IN_STEREO,
                AudioFormat.ENCODING_PCM_16BIT,
            ).coerceAtLeast(1920 * 4)
            val rec = AudioRecord.Builder()
                .setAudioFormat(fmt)
                .setBufferSizeInBytes(minBuf)
                .setAudioPlaybackCaptureConfig(pbCfg)
                .build()
            if (rec.state != AudioRecord.STATE_INITIALIZED) {
                rec.release()
                return
            }
            rec.startRecording()
            audioRecord = rec
            val t = Thread({
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
                val frameBytes = ByteArray(1920) // 480 stereo samples * 4B = 20ms @ 24kHz
                while (capturing.get() && audioRecord === rec) {
                    var offset = 0
                    var broken = false
                    while (offset < frameBytes.size && capturing.get()) {
                        val n = rec.read(frameBytes, offset, frameBytes.size - offset)
                        if (n <= 0) {
                            broken = true
                            break
                        }
                        offset += n
                    }
                    if (broken) break
                    if (!KukuNativeBridge.onAudioPcm24k(frameBytes)) {
                        enqueueAudioPcm24k(frameBytes.copyOf())
                    }
                }
            }, "kuku-audio-playback-cap")
            t.isDaemon = true
            t.start()
            audioCaptureThread = t
        }
    }

    private fun registerDisplayRotationWatcher(handler: Handler) {
        val dm = getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager ?: return
        val listener = object : DisplayManager.DisplayListener {
            override fun onDisplayAdded(displayId: Int) {}
            override fun onDisplayRemoved(displayId: Int) {}
            override fun onDisplayChanged(displayId: Int) {
                if (displayId != Display.DEFAULT_DISPLAY || !capturing.get()) return
                val (newW, newH) = computeEvenCaptureBounds()
                if (newW != currentWidth || newH != currentHeight) {
                    reconfigureSurfaceForSize(newW, newH, preferH264.get())
                }
            }
        }
        dm.registerDisplayListener(listener, handler)
        displayListener = listener
    }

    private fun computeEvenCaptureBounds(): Pair<Int, Int> {
        val rawW: Int
        val rawH: Int
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val wm = getSystemService(Context.WINDOW_SERVICE) as WindowManager
            val bounds = wm.currentWindowMetrics.bounds
            rawW = bounds.width().coerceAtLeast(360)
            rawH = bounds.height().coerceAtLeast(360)
        } else {
            val dm = resources.displayMetrics
            rawW = dm.widthPixels.coerceAtLeast(360)
            rawH = dm.heightPixels.coerceAtLeast(360)
        }
        val longEdge = max(rawW, rawH)
        var scale = if (longEdge > 1600) 1600.0 / longEdge else 1.0
        val shortLimit = targetMaxShortEdge.get()
        if (shortLimit > 0) {
            val curShort = minOf(rawW, rawH) * scale
            if (curShort > shortLimit) {
                scale *= shortLimit.toDouble() / curShort
            }
        }
        val capW = ((rawW * scale).roundToInt().coerceAtLeast(360)) and -2
        val capH = ((rawH * scale).roundToInt().coerceAtLeast(360)) and -2
        return Pair(capW, capH)
    }

    private fun setupActiveCaptureSurface(width: Int, height: Int, useH264: Boolean): Surface? {
        if (useH264) {
            val h264Surface = startHardwareVideoEncoder(width, height, preferHevc.get())
            if (h264Surface != null) {
                h264Active.set(true)
                return h264Surface
            }
        }
        h264Active.set(false)
        return startImageReaderCapture(width, height)
    }

    private fun reconfigureSurfaceForSize(width: Int, height: Int, useH264: Boolean) {
        val vd = virtualDisplay ?: return
        val handler = captureHandler ?: return
        handler.post {
            if (!capturing.get()) return@post
            stopEncoderAndReaderOnly()
            currentWidth = width and -2
            currentHeight = height and -2
            val newSurface = setupActiveCaptureSurface(currentWidth, currentHeight, useH264)
                ?: return@post
            runCatching {
                vd.resize(currentWidth, currentHeight, currentDpi)
                vd.surface = newSurface
            }
        }
    }

    private fun startHardwareVideoEncoder(width: Int, height: Int, tryHevc: Boolean): Surface? {
        if (tryHevc) {
            val hevcSurface = tryStartCodecByMime(MediaFormat.MIMETYPE_VIDEO_HEVC, width, height, isHevc = true)
            if (hevcSurface != null) {
                return hevcSurface
            }
        }
        return tryStartCodecByMime(MediaFormat.MIMETYPE_VIDEO_AVC, width, height, isHevc = false)
    }

    private fun selectAvcLevel(width: Int, height: Int, fps: Int): Int {
        val mbPerFrame = ((width + 15) / 16) * ((height + 15) / 16)
        val mbPerSec = mbPerFrame.toLong() * fps.coerceAtLeast(1).toLong()
        return when {
            mbPerFrame <= 3_600 && mbPerSec <= 108_000L -> MediaCodecInfo.CodecProfileLevel.AVCLevel31
            mbPerFrame <= 8_192 && mbPerSec <= 245_760L -> MediaCodecInfo.CodecProfileLevel.AVCLevel4
            mbPerFrame <= 8_704 && mbPerSec <= 522_240L -> MediaCodecInfo.CodecProfileLevel.AVCLevel42
            mbPerFrame <= 22_080 && mbPerSec <= 589_824L -> MediaCodecInfo.CodecProfileLevel.AVCLevel5
            mbPerFrame <= 36_864 && mbPerSec <= 983_040L -> MediaCodecInfo.CodecProfileLevel.AVCLevel51
            else -> MediaCodecInfo.CodecProfileLevel.AVCLevel52
        }
    }

    private fun applyLowLatencyVideoFlags(fmt: MediaFormat, bps: Int, fps: Int) {
        fmt.setInteger(
            MediaFormat.KEY_COLOR_FORMAT,
            MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface,
        )
        fmt.setInteger(MediaFormat.KEY_BIT_RATE, bps)
        fmt.setInteger(MediaFormat.KEY_FRAME_RATE, fps)
        fmt.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 180_000L)
        fmt.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 10)
        fmt.setInteger(MediaFormat.KEY_PRIORITY, 0)
        fmt.setInteger(MediaFormat.KEY_OPERATING_RATE, fps.coerceAtLeast(60))
        fmt.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            fmt.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            fmt.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
        }
        // Vendor hardware low-latency keys (silently ignored on unsupported SoCs)
        fmt.setInteger("vendor.qti-ext-enc-low-latency.enable", 1)
        fmt.setInteger("vendor.rtc-ext-enc-low-latency.enable", 1)
        fmt.setInteger("vendor.hisi-ext-low-latency-video-dec.video-scene-for-low-latency-req", 1)
    }

    private fun tryStartCodecByMime(mime: String, width: Int, height: Int, isHevc: Boolean): Surface? {
        return runCatching {
            val fps = targetFps.get().coerceIn(15, 60)
            val bps = targetBitrateBps.get().coerceIn(400_000, 16_000_000)
            val format = MediaFormat.createVideoFormat(mime, width, height).apply {
                applyLowLatencyVideoFlags(this, bps, fps)
                if (!isHevc) {
                    setInteger(
                        MediaFormat.KEY_PROFILE,
                        MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline,
                    )
                    setInteger(
                        MediaFormat.KEY_LEVEL,
                        selectAvcLevel(width, height, fps),
                    )
                }
            }
            val codec = MediaCodec.createEncoderByType(mime)
            try {
                codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            } catch (_: Throwable) {
                // Retry without explicit profile/level while keeping zero-B-frame & low-latency flags!
                val fallbackFmt = MediaFormat.createVideoFormat(mime, width, height).apply {
                    applyLowLatencyVideoFlags(this, bps, fps)
                }
                codec.configure(fallbackFmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            }
            val surface = codec.createInputSurface()
            codec.start()

            cachedSpsPps = null
            mediaCodec = codec
            codecInputSurface = surface
            runningEncoder.set(true)

            val drain = Thread({
                drainMediaCodecLoop(codec, width, height, isHevc)
            }, "kuku-mediacodec-drain")
            drain.isDaemon = true
            drain.start()
            encoderDrainThread = drain
            captureHandler?.postDelayed({ requestSyncFrameInternal() }, 140L)
            surface
        }.getOrNull()
    }

    private fun extractCsdFromOutputFormat(fmt: MediaFormat): ByteArray? {
        val parts = ArrayList<ByteArray>(3)
        var total = 0
        for (key in arrayOf("csd-0", "csd-1", "csd-2")) {
            val bb = runCatching { fmt.getByteBuffer(key) }.getOrNull() ?: continue
            val dup = bb.duplicate()
            val rem = dup.remaining()
            if (rem > 0) {
                val arr = ByteArray(rem)
                dup.get(arr)
                parts.add(arr)
                total += rem
            }
        }
        if (total == 0) return null
        val merged = ByteArray(total)
        var pos = 0
        for (p in parts) {
            System.arraycopy(p, 0, merged, pos, p.size)
            pos += p.size
        }
        return merged
    }

    private fun drainMediaCodecLoop(codec: MediaCodec, width: Int, height: Int, isHevc: Boolean) {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_DISPLAY)
        val info = MediaCodec.BufferInfo()
        var emittedAnyVcl = false
        while (runningEncoder.get()) {
            val outIndex = try {
                codec.dequeueOutputBuffer(info, 20_000L)
            } catch (_: Throwable) {
                break
            }
            if (outIndex == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                runCatching { codec.outputFormat }
                    .getOrNull()
                    ?.let { fmt ->
                        extractCsdFromOutputFormat(fmt)?.let { csd ->
                            cachedSpsPps = csd
                        }
                    }
                continue
            }
            if (outIndex >= 0) {
                try {
                    val buf = codec.getOutputBuffer(outIndex)
                    if (buf != null && info.size > 0) {
                        buf.position(info.offset)
                        buf.limit(info.offset + info.size)
                        val chunk = ByteArray(info.size)
                        buf.get(chunk)

                        val isConfig = (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0
                        if (isConfig) {
                            cachedSpsPps = chunk
                        } else {
                            val isKey = ((info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0) || !emittedAnyVcl
                            emittedAnyVcl = true
                            val payload = if (isKey) {
                                val csd = cachedSpsPps
                                if (csd != null && csd.isNotEmpty() && !startsWithParameterSet(chunk, isHevc)) {
                                    ByteArray(csd.size + chunk.size).also { out ->
                                        System.arraycopy(csd, 0, out, 0, csd.size)
                                        System.arraycopy(chunk, 0, out, csd.size, chunk.size)
                                    }
                                } else {
                                    chunk
                                }
                            } else {
                                chunk
                            }
                            if (!KukuNativeBridge.onEncodedFrame(width, height, 0, isKey, isHevc, payload)) {
                                enqueueH264Frame(width, height, isKey, isHevc, payload)
                            } else {
                                latestWidth = width
                                latestHeight = height
                                h264Sequence.incrementAndGet()
                            }
                        }
                    }
                } finally {
                    runCatching { codec.releaseOutputBuffer(outIndex, false) }
                }
            }
        }
    }

    private fun startsWithParameterSet(annexB: ByteArray, isHevc: Boolean): Boolean {
        if (annexB.size < 5) return false
        val hasStart4 = annexB[0].toInt() == 0 &&
            annexB[1].toInt() == 0 &&
            annexB[2].toInt() == 0 &&
            annexB[3].toInt() == 1
        if (!hasStart4) return false
        return if (isHevc) {
            val nalType = (annexB[4].toInt() ushr 1) and 0x3f
            nalType == 32 || nalType == 33
        } else {
            (annexB[4].toInt() and 0x1f) == 7
        }
    }

    private fun startImageReaderCapture(width: Int, height: Int): Surface {
        val handler = captureHandler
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
        imageReader = reader
        return reader.surface
    }

    private fun stopEncoderAndReaderOnly() {
        runningEncoder.set(false)
        encoderDrainThread?.interrupt()
        encoderDrainThread = null
        runCatching { mediaCodec?.stop() }
        runCatching { mediaCodec?.release() }
        mediaCodec = null
        runCatching { codecInputSurface?.release() }
        codecInputSurface = null
        runCatching { imageReader?.close() }
        imageReader = null
        cachedSpsPps = null
        h264Active.set(false)
    }

    private fun stopCaptureInternal() {
        capturing.set(false)
        pushNativeAgentStatus(false)
        displayListener?.let { listener ->
            (getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager)
                ?.unregisterDisplayListener(listener)
        }
        displayListener = null
        stopEncoderAndReaderOnly()
        audioRecord?.let { rec ->
            runCatching { rec.stop() }
            runCatching { rec.release() }
        }
        audioRecord = null
        audioCaptureThread = null
        virtualDisplay?.release()
        virtualDisplay = null
        projection?.stop()
        projection = null
        captureThread?.quitSafely()
        captureThread = null
        captureHandler = null
        synchronized(h264Lock) {
            h264Queue.clear()
        }
        synchronized(audioLock) {
            audioQueue.clear()
        }
        if (activeService === this) {
            activeService = null
        }
    }

    private fun requestSyncFrameInternal() {
        val codec = mediaCodec ?: return
        runCatching {
            val params = Bundle().apply {
                putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
            }
            codec.setParameters(params)
        }
    }

    private fun updateBitrateInternal(bitrateBps: Int) {
        val clamped = bitrateBps.coerceIn(400_000, 16_000_000)
        if (kotlin.math.abs(clamped - targetBitrateBps.get()) < 24_000) return
        targetBitrateBps.set(clamped)
        val codec = mediaCodec ?: return
        runCatching {
            val params = Bundle().apply {
                putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, clamped)
            }
            codec.setParameters(params)
        }
    }

    @Volatile
    private var lastShapeReconfigMs = 0L

    private fun updateStreamShapeInternal(maxShortEdge: Int?, fps: Int?, useHevc: Boolean?) {
        var needsReconfig = false
        val now = android.os.SystemClock.uptimeMillis()
        if (maxShortEdge != null) {
            // Map default `0` to `720` on mobile so 20:9 phones encode crisp 720x1600 in <2.5ms
            // instead of 1080x2400, while still honoring explicit 1080p HD requests!
            val normEdge = if (maxShortEdge <= 0) 720 else maxShortEdge.coerceIn(540, 1080)
            val prevEdge = targetMaxShortEdge.get()
            if (prevEdge != normEdge && (!capturing.get() || now - lastShapeReconfigMs >= 3000L)) {
                targetMaxShortEdge.set(normEdge)
                needsReconfig = true
            }
        }
        if (fps != null) {
            val normFps = fps.coerceIn(15, 60)
            targetFps.set(normFps)
        }
        if (useHevc != null && preferHevc.getAndSet(useHevc) != useHevc) {
            needsReconfig = true
        }
        if (needsReconfig && capturing.get()) {
            val (newW, newH) = computeEvenCaptureBounds()
            if (newW != currentWidth || newH != currentHeight || useHevc != null) {
                lastShapeReconfigMs = now
                reconfigureSurfaceForSize(newW, newH, preferH264.get())
            }
        }
    }

    private fun setCaptureModeInternal(useH264: Boolean) {
        val prev = preferH264.getAndSet(useH264)
        if (!capturing.get()) return
        if (prev == useH264 && h264Active.get() == useH264) return
        reconfigureSurfaceForSize(currentWidth, currentHeight, useH264)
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
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Active remote control session indicator"
            setShowBadge(false)
            setSound(null, null)
            enableVibration(false)
        }
        manager.createNotificationChannel(channel)
    }

    private fun buildAntiSpyNotification(
        activeCount: Int,
        peerLabel: String?,
        activityLabel: String?,
    ): Notification {
        val stopIntent = Intent(this, KukuMediaProjectionService::class.java).apply {
            action = ACTION_STOP_CAPTURE
        }
        val stopPending = PendingIntent.getService(
            this,
            901,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val disconnectIntent = Intent(this, KukuMediaProjectionService::class.java).apply {
            action = ACTION_DISCONNECT_SESSIONS
        }
        val disconnectPending = PendingIntent.getService(
            this,
            902,
            disconnectIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val builder = if (activeCount > 0) {
            val peerText = peerLabel?.takeIf { it.isNotBlank() } ?: "同账号远端设备"
            val actText = activityLabel?.takeIf { it.isNotBlank() } ?: "正在实时观看屏幕"
            Notification.Builder(this, CHANNEL_ID)
                .setContentTitle("正在被远程控制 · $peerText")
                .setContentText("$actText（点击下方按钮或连按两次音量下键立即断开）")
                .setSmallIcon(android.R.drawable.ic_menu_view)
                .setOngoing(true)
                .addAction(
                    Notification.Action.Builder(
                        null,
                        "断开本次连接",
                        disconnectPending,
                    ).build(),
                )
        } else {
            Notification.Builder(this, CHANNEL_ID)
                .setContentTitle("KuKu 远程被控待命中")
                .setContentText("本机被控已开启，当前暂无设备连入")
                .setSmallIcon(android.R.drawable.ic_menu_view)
                .setOngoing(true)
        }
        return builder
            .setOnlyAlertOnce(true)
            .addAction(
                Notification.Action.Builder(
                    null,
                    "关闭被控",
                    stopPending,
                ).build(),
            )
            .build()
    }

    @Volatile
    private var lastNotifiedSig: String = ""

    private fun updateNoticeInternal(activeCount: Int, peerLabel: String, activityLabel: String) {
        if (!capturing.get()) return
        val sig = "$activeCount|${peerLabel.trim()}"
        if (sig == lastNotifiedSig) return
        lastNotifiedSig = sig
        val manager = getSystemService(NotificationManager::class.java) ?: return
        runCatching {
            manager.notify(
                NOTIFICATION_ID,
                buildAntiSpyNotification(activeCount, peerLabel, activityLabel),
            )
        }
    }

    companion object {
        const val ACTION_START_CAPTURE = "com.kukuvm.remote.agent.START_CAPTURE"
        const val ACTION_START = ACTION_START_CAPTURE
        const val ACTION_STOP_CAPTURE = "com.kukuvm.remote.agent.STOP_CAPTURE"
        const val ACTION_DISCONNECT_SESSIONS = "com.kukuvm.remote.agent.DISCONNECT_SESSIONS"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_DATA_INTENT = "data_intent"
        const val EXTRA_RESULT_DATA = EXTRA_DATA_INTENT
        const val EXTRA_WIDTH = "width"
        const val EXTRA_HEIGHT = "height"
        const val EXTRA_DPI = "dpi"
        const val EXTRA_PEER_LABEL = "peer_label"

        private const val CHANNEL_ID = "kuku_remote_host_session_silent"
        private const val NOTIFICATION_ID = 4401

        @Volatile
        private var activeService: KukuMediaProjectionService? = null

        private val capturing = AtomicBoolean(false)
        private val preferH264 = AtomicBoolean(true)
        private val preferHevc = AtomicBoolean(false)
        private val h264Active = AtomicBoolean(false)
        private val targetBitrateBps = AtomicInteger(2_000_000)
        private val targetMaxShortEdge = AtomicInteger(720)
        private val targetFps = AtomicInteger(60)

        private val frameLock = Any()
        private val frameSequence = AtomicLong(0L)

        private val h264Lock = Any()
        private val h264Sequence = AtomicLong(0L)
        private val h264Queue = ArrayDeque<EncodedAndroidH264Frame>(64)

        private val audioLock = Any()
        private val audioQueue = ArrayDeque<ByteArray>(24)

        private fun enqueueAudioPcm24k(pcm1920: ByteArray) {
            synchronized(audioLock) {
                while (audioQueue.size >= 20) {
                    audioQueue.removeFirst()
                }
                audioQueue.addLast(pcm1920)
            }
        }

        fun drainAudioPcm24k(maxChunks: Int = 6): List<ByteArray> = synchronized(audioLock) {
            if (audioQueue.isEmpty()) return emptyList()
            val out = ArrayList<ByteArray>(minOf(maxChunks, audioQueue.size))
            while (out.size < maxChunks && audioQueue.isNotEmpty()) {
                out.add(audioQueue.removeFirst())
            }
            out
        }

        @Volatile
        private var latestRgbaFrame: ByteArray? = null

        @Volatile
        private var latestWidth: Int = 0

        @Volatile
        private var latestHeight: Int = 0

        fun isCapturing(): Boolean = capturing.get()

        fun isH264Active(): Boolean = h264Active.get()

        fun latestFrameSeq(): Long = frameSequence.get()

        fun latestH264Seq(): Long = h264Sequence.get()

        private fun enqueueH264Frame(
            width: Int,
            height: Int,
            keyframe: Boolean,
            isHevc: Boolean,
            payload: ByteArray,
        ) {
            val seq = h264Sequence.incrementAndGet()
            val unit = EncodedAndroidH264Frame(
                seq = seq,
                width = width,
                height = height,
                keyframe = keyframe,
                isHevc = isHevc,
                annexB = payload,
            )
            synchronized(h264Lock) {
                if (keyframe) {
                    h264Queue.clear()
                } else if (h264Queue.size >= 60) {
                    h264Queue.removeFirst()
                }
                h264Queue.addLast(unit)
                latestWidth = width
                latestHeight = height
            }
        }

        fun popNextH264Frame(sinceSeq: Long): EncodedAndroidH264Frame? = synchronized(h264Lock) {
            if (h264Queue.isEmpty()) return null
            if (sinceSeq <= 0L) {
                return h264Queue.lastOrNull { it.keyframe }
            }
            // Instant catch-up: jump directly to newest IDR keyframe if a newer GOP arrived while congested
            h264Queue.lastOrNull { it.seq > sinceSeq && it.keyframe }
                ?: h264Queue.firstOrNull { it.seq > sinceSeq }
        }

        fun requestSyncFrame() {
            activeService?.requestSyncFrameInternal()
        }

        fun setBitrate(bitrateBps: Int) {
            activeService?.updateBitrateInternal(bitrateBps)
                ?: targetBitrateBps.set(bitrateBps.coerceIn(400_000, 16_000_000))
        }

        fun setStreamShape(maxShortEdge: Int?, fps: Int?, useHevc: Boolean?) {
            val svc = activeService
            if (svc != null) {
                svc.updateStreamShapeInternal(maxShortEdge, fps, useHevc)
            } else {
                if (maxShortEdge != null) {
                    targetMaxShortEdge.set(if (maxShortEdge <= 0) 720 else maxShortEdge.coerceIn(540, 1080))
                }
                if (fps != null) {
                    targetFps.set(fps.coerceIn(15, 60))
                }
                if (useHevc != null) {
                    preferHevc.set(useHevc)
                }
            }
        }

        fun setCaptureMode(useH264: Boolean) {
            activeService?.setCaptureModeInternal(useH264) ?: preferH264.set(useH264)
        }

        fun updateLiveSessionNotice(activeCount: Int, peerLabel: String, activityLabel: String) {
            activeService?.updateNoticeInternal(activeCount, peerLabel, activityLabel)
        }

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
