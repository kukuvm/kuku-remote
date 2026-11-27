package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.graphics.Color
import android.graphics.PixelFormat
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.widget.FrameLayout
import android.widget.TextView
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Agent-side Accessibility host for zero-ADB multitouch injection and anti-spy hardware kill switch.
 *
 * Security guarantees:
 * - Only runs in `agent` and `full` flavors; absent from App Store `controller` builds.
 * - Double-pressing **Volume Down** within 500ms immediately terminates every active remote
 *   session, releases all virtual pointer slots, disables AMOLED privacy blackout, and alerts
 *   the foreground notification / Rust KRP host bridge.
 */
class KukuAccessibilityService : AccessibilityService() {

    private var synthesizer: AccessibilitySlotSynthesizer? = null
    private val lastVolumeDownMs = AtomicLong(0L)
    private val mainHandler = Handler(Looper.getMainLooper())
    private var blackoutView: View? = null

    override fun onServiceConnected() {
        super.onServiceConnected()
        synthesizer = AccessibilitySlotSynthesizer(this)
        instance = this
        serviceConnected.set(true)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        // Touch injection only; KuKu never scrapes UI hierarchies or passwords from other apps.
    }

    override fun onInterrupt() {
        synthesizer?.releaseAllPointers()
    }

    override fun onKeyEvent(event: KeyEvent?): Boolean {
        if (event != null &&
            event.action == KeyEvent.ACTION_DOWN &&
            event.keyCode == KeyEvent.KEYCODE_VOLUME_DOWN &&
            event.repeatCount == 0 &&
            activeRemoteSessions.get() > 0
        ) {
            val now = SystemClock.elapsedRealtime()
            val prev = lastVolumeDownMs.getAndSet(now)
            if (prev > 0L && (now - prev) <= DOUBLE_PRESS_WINDOW_MS) {
                lastVolumeDownMs.set(0L)
                triggerEmergencyDisconnect("hardware_volume_down_double_press")
                return true
            }
        }
        return super.onKeyEvent(event)
    }

    override fun onDestroy() {
        hideBlackoutOverlay()
        synthesizer?.releaseAllPointers()
        synthesizer = null
        serviceConnected.set(false)
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }

    fun dispatchNormalizedTouch(
        pointerId: Int,
        phase: PointerPhase,
        normX: Float,
        normY: Float,
    ): Boolean {
        val synth = synthesizer ?: return false
        val metrics = resources.displayMetrics
        val xPx = normX.coerceIn(0f, 1f) * metrics.widthPixels
        val yPx = normY.coerceIn(0f, 1f) * metrics.heightPixels
        return synth.dispatchPointer(
            pointerId = pointerId,
            phase = phase,
            xPx = xPx,
            yPx = yPx,
            displayWidthPx = metrics.widthPixels,
            displayHeightPx = metrics.heightPixels,
        )
    }

    fun performNav(action: GlobalNavAction): Boolean =
        synthesizer?.performGlobalNav(action) ?: false

    fun setBlackoutOverlayEnabled(enabled: Boolean) {
        if (enabled && activeSessionCount() == 0) {
            setRemoteSessionActiveCount(1)
        }
        setBlackoutState(enabled)
        if (enabled) {
            showBlackoutOverlay()
        } else {
            hideBlackoutOverlay()
        }
    }

    private fun showBlackoutOverlay() {
        mainHandler.post {
            if (!blackoutEnabled.get() || blackoutView != null) {
                return@post
            }
            val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return@post
            val container = FrameLayout(this).apply {
                setBackgroundColor(Color.BLACK)
            }
            val hint = TextView(this).apply {
                text = "KuKu Remote Privacy Blackout · Vol-Down x2 to disconnect"
                setTextColor(0x33FFFFFF)
                textSize = 11f
                gravity = Gravity.CENTER
            }
            container.addView(
                hint,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.WRAP_CONTENT,
                    FrameLayout.LayoutParams.WRAP_CONTENT,
                    Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL,
                ),
            )
            val params = WindowManager.LayoutParams(
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.MATCH_PARENT,
                WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
                WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                    WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                    WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                PixelFormat.OPAQUE,
            )
            runCatching {
                wm.addView(container, params)
                blackoutView = container
            }
        }
    }

    private fun hideBlackoutOverlay() {
        mainHandler.post {
            val view = blackoutView ?: return@post
            blackoutView = null
            val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return@post
            runCatching { wm.removeViewImmediate(view) }
        }
    }

    companion object {
        const val ACTION_EMERGENCY_DISCONNECT = "com.kukuvm.remote.agent.ACTION_EMERGENCY_DISCONNECT"
        private const val DOUBLE_PRESS_WINDOW_MS = 500L

        @Volatile
        var instance: KukuAccessibilityService? = null
            private set

        private val serviceConnected = AtomicBoolean(false)
        private val activeRemoteSessions = AtomicInteger(0)
        private val blackoutEnabled = AtomicBoolean(false)
        private val disconnectListeners = CopyOnWriteArraySet<(String) -> Unit>()

        fun isConnected(): Boolean = serviceConnected.get()

        fun activeSessionCount(): Int = activeRemoteSessions.get()

        fun isBlackoutActive(): Boolean = blackoutEnabled.get()

        fun setRemoteSessionActiveCount(count: Int) {
            activeRemoteSessions.set(count.coerceAtLeast(0))
            if (count <= 0) {
                blackoutEnabled.set(false)
                instance?.hideBlackoutOverlay()
                instance?.synthesizer?.releaseAllPointers()
            }
        }

        fun setBlackoutState(enabled: Boolean) {
            val active = enabled && activeRemoteSessions.get() > 0
            blackoutEnabled.set(active)
            if (!active) {
                instance?.hideBlackoutOverlay()
            }
        }

        fun registerEmergencyDisconnectListener(listener: (String) -> Unit) {
            disconnectListeners.add(listener)
        }

        fun unregisterEmergencyDisconnectListener(listener: (String) -> Unit) {
            disconnectListeners.remove(listener)
        }

        fun triggerEmergencyDisconnect(reason: String) {
            activeRemoteSessions.set(0)
            blackoutEnabled.set(false)
            instance?.hideBlackoutOverlay()
            instance?.synthesizer?.releaseAllPointers()
            instance?.let { svc ->
                svc.sendBroadcast(
                    Intent(ACTION_EMERGENCY_DISCONNECT).apply {
                        `package` = svc.packageName
                        putExtra("reason", reason)
                    },
                )
            }
            disconnectListeners.forEach { listener ->
                runCatching { listener(reason) }
            }
        }
    }
}
