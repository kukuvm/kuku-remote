package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.content.Intent
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.DisplayMetrics
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import java.util.concurrent.CopyOnWriteArraySet
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

/**
 * Agent-side Accessibility host for zero-ADB multitouch injection, system-wide active remote
 * control floating guard pill (`TYPE_ACCESSIBILITY_OVERLAY`), and anti-spy hardware kill switch.
 *
 * Security guarantees:
 * - Only runs in `agent` and `full` flavors; absent from App Store `controller` builds.
 * - Whenever ≥1 remote controller is connected (`activeRemoteSessions > 0`), displays an
 *   unmistakable floating security capsule across all apps showing who is controlling the phone,
 *   live behavior status, and a 1-tap Disconnect button (no `SYSTEM_ALERT_WINDOW` permission needed).
 * - Double-pressing **Volume Down** within 500ms immediately terminates every active remote
 *   session, releases all virtual pointer slots, disables AMOLED privacy blackout, and alerts
 *   the foreground notification / Rust KRP host bridge.
 */
class KukuAccessibilityService : AccessibilityService() {

    private var synthesizer: AccessibilitySlotSynthesizer? = null
    private val lastVolumeDownMs = AtomicLong(0L)
    private val mainHandler = Handler(Looper.getMainLooper())
    private var blackoutView: View? = null
    private var blackoutHintView: TextView? = null
    private var guardOverlayView: View? = null
    private var guardTitleView: TextView? = null
    private var guardSubView: TextView? = null
    private var guardLayoutParams: WindowManager.LayoutParams? = null

    override fun onServiceConnected() {
        super.onServiceConnected()
        synthesizer = AccessibilitySlotSynthesizer(this)
        instance = this
        serviceConnected.set(true)
        if (activeRemoteSessions.get() > 0) {
            refreshOverlaysOnMain()
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        // Touch injection & security guard only; KuKu never scrapes UI hierarchies or passwords.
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
        hideGuardOverlay()
        hideBlackoutOverlay()
        synthesizer?.destroy()
        synthesizer = null
        serviceConnected.set(false)
        if (instance === this) {
            instance = null
        }
        super.onDestroy()
    }

    private fun dp(value: Float): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value,
            resources.displayMetrics,
        ).toInt()

    private fun realDisplaySize(): Pair<Int, Int> {
        val wm = getSystemService(WINDOW_SERVICE) as? WindowManager
        if (wm != null) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val bounds = wm.maximumWindowMetrics.bounds
                return bounds.width().coerceAtLeast(360) to bounds.height().coerceAtLeast(360)
            }
            val dm = DisplayMetrics()
            @Suppress("DEPRECATION")
            wm.defaultDisplay?.getRealMetrics(dm)
            if (dm.widthPixels > 0 && dm.heightPixels > 0) {
                return dm.widthPixels to dm.heightPixels
            }
        }
        val fallback = resources.displayMetrics
        return fallback.widthPixels.coerceAtLeast(360) to fallback.heightPixels.coerceAtLeast(360)
    }

    fun dispatchNormalizedTouch(
        pointerId: Int,
        phase: PointerPhase,
        normX: Float,
        normY: Float,
    ): Boolean {
        val synth = synthesizer ?: return false
        val (dispW, dispH) = realDisplaySize()
        val xPx = normX.coerceIn(0f, 1f) * dispW
        val yPx = normY.coerceIn(0f, 1f) * dispH
        return synth.dispatchPointer(
            pointerId = pointerId,
            phase = phase,
            xPx = xPx,
            yPx = yPx,
            displayWidthPx = dispW,
            displayHeightPx = dispH,
        )
    }

    fun performNav(action: GlobalNavAction): Boolean =
        synthesizer?.performGlobalNav(action) ?: false

    fun adjustSystemVolume(direction: Int): Boolean {
        val am = getSystemService(AUDIO_SERVICE) as? AudioManager ?: return false
        val dir = if (direction >= 0) AudioManager.ADJUST_RAISE else AudioManager.ADJUST_LOWER
        return runCatching {
            am.adjustVolume(dir, AudioManager.FLAG_SHOW_UI)
            true
        }.getOrDefault(false)
    }

    fun wakeDeviceScreen(): Boolean {
        val pm = getSystemService(POWER_SERVICE) as? PowerManager ?: return false
        return runCatching {
            @Suppress("DEPRECATION")
            val wl = pm.newWakeLock(
                PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP,
                "kuku:remote_a11y_wake",
            )
            wl.acquire(3_000L)
            true
        }.getOrDefault(false)
    }

    fun setBlackoutOverlayEnabled(enabled: Boolean) {
        if (enabled && activeSessionCount() == 0) {
            activeRemoteSessions.set(1)
        }
        setBlackoutState(enabled)
        refreshOverlaysOnMain()
    }

    private fun refreshOverlaysOnMain() {
        mainHandler.post {
            val count = activeRemoteSessions.get()
            val peer = latestControllerName.ifBlank { "远端设备" }
            val act = latestActivityLabel.ifBlank { "正在实时观看屏幕" }

            if (count <= 0) {
                hideGuardOverlayImmediate()
                hideBlackoutOverlayImmediate()
                return@post
            }

            if (blackoutEnabled.get()) {
                hideGuardOverlayImmediate()
                showOrUpdateBlackoutOverlayImmediate(peer, act)
            } else {
                hideBlackoutOverlayImmediate()
                showOrUpdateGuardOverlayImmediate(count, peer, act)
            }
        }
    }

    private fun showOrUpdateGuardOverlayImmediate(count: Int, peerName: String, activityText: String) {
        val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return
        val titleStr = if (count > 1) {
            "正在被远控 ($count 台) · $peerName"
        } else {
            "正在被远控 · $peerName"
        }

        val existing = guardOverlayView
        if (existing != null) {
            guardTitleView?.text = titleStr
            guardSubView?.text = activityText
            return
        }

        val pillBg = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(999f).toFloat()
            setColor(Color.parseColor("#EB0F172A"))
            setStroke(dp(1f).coerceAtLeast(1), Color.parseColor("#8810B981"))
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = pillBg
            setPadding(dp(12f), dp(7f), dp(8f), dp(7f))
            elevation = dp(8f).toFloat()
        }

        val dotBg = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(Color.parseColor("#10B981"))
        }
        val dot = View(this).apply {
            background = dotBg
        }
        root.addView(
            dot,
            LinearLayout.LayoutParams(dp(8f), dp(8f)).apply {
                rightMargin = dp(8f)
            },
        )

        val textCol = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
        }
        val titleTv = TextView(this).apply {
            text = titleStr
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setTypeface(typeface, Typeface.BOLD)
            maxLines = 1
        }
        val subTv = TextView(this).apply {
            text = activityText
            setTextColor(Color.parseColor("#A7F3D0"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f)
            maxLines = 1
        }
        textCol.addView(titleTv)
        textCol.addView(subTv)
        root.addView(
            textCol,
            LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                rightMargin = dp(10f)
            },
        )

        val btnBg = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(999f).toFloat()
            setColor(Color.parseColor("#DC2626"))
        }
        val disconnectBtn = TextView(this).apply {
            text = "断开"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
            setTypeface(typeface, Typeface.BOLD)
            background = btnBg
            setPadding(dp(11f), dp(5f), dp(11f), dp(5f))
            setOnClickListener {
                triggerEmergencyDisconnect("mobile_overlay_disconnect")
            }
        }
        root.addView(disconnectBtn)

        val params = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            x = 0
            y = dp(42f)
        }

        // Allow local phone owner to drag the floating capsule anywhere so it never obstructs UI
        var downRawX = 0f
        var downRawY = 0f
        var startParamX = 0
        var startParamY = 0
        var dragging = false
        root.setOnTouchListener { _, ev ->
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = ev.rawX
                    downRawY = ev.rawY
                    startParamX = params.x
                    startParamY = params.y
                    dragging = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = (ev.rawX - downRawX).toInt()
                    val dy = (ev.rawY - downRawY).toInt()
                    if (!dragging && (abs(dx) > dp(6f) || abs(dy) > dp(6f))) {
                        dragging = true
                    }
                    if (dragging) {
                        params.x = startParamX + dx
                        params.y = (startParamY + dy).coerceAtLeast(dp(16f))
                        runCatching { wm.updateViewLayout(root, params) }
                    }
                    true
                }
                else -> dragging
            }
        }

        runCatching {
            wm.addView(root, params)
            guardOverlayView = root
            guardTitleView = titleTv
            guardSubView = subTv
            guardLayoutParams = params
        }
    }

    private fun hideGuardOverlay() {
        mainHandler.post { hideGuardOverlayImmediate() }
    }

    private fun hideGuardOverlayImmediate() {
        val view = guardOverlayView ?: return
        guardOverlayView = null
        guardTitleView = null
        guardSubView = null
        guardLayoutParams = null
        val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return
        runCatching { wm.removeViewImmediate(view) }
    }

    private fun showOrUpdateBlackoutOverlayImmediate(peerName: String, activityText: String) {
        val hintStr = "KuKu 远程隐私防窥托管中 · $peerName ($activityText) · 连按两次音量下键立即断开"
        if (blackoutView != null) {
            blackoutHintView?.text = hintStr
            return
        }
        val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return
        val container = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
        }
        val hint = TextView(this).apply {
            text = hintStr
            setTextColor(0x44FFFFFF)
            textSize = 11f
            gravity = Gravity.CENTER
            setPadding(dp(16f), dp(12f), dp(16f), dp(28f))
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
            blackoutHintView = hint
        }
    }

    private fun hideBlackoutOverlay() {
        mainHandler.post { hideBlackoutOverlayImmediate() }
    }

    private fun hideBlackoutOverlayImmediate() {
        val view = blackoutView ?: return
        blackoutView = null
        blackoutHintView = null
        val wm = getSystemService(WINDOW_SERVICE) as? WindowManager ?: return
        runCatching { wm.removeViewImmediate(view) }
    }

    companion object {
        const val ACTION_EMERGENCY_DISCONNECT = "com.kukuvm.remote.agent.ACTION_EMERGENCY_DISCONNECT"
        private const val DOUBLE_PRESS_WINDOW_MS = 500L

        @Volatile
        var instance: KukuAccessibilityService? = null
            private set

        @Volatile
        private var latestControllerName: String = ""

        @Volatile
        private var latestActivityLabel: String = ""

        private val serviceConnected = AtomicBoolean(false)
        private val activeRemoteSessions = AtomicInteger(0)
        private val blackoutEnabled = AtomicBoolean(false)
        private val disconnectListeners = CopyOnWriteArraySet<(String) -> Unit>()

        fun isConnected(): Boolean = serviceConnected.get()

        fun activeSessionCount(): Int = activeRemoteSessions.get()

        fun isBlackoutActive(): Boolean = blackoutEnabled.get()

        fun updateRemoteGuardState(count: Int, controllerName: String, activityLabel: String) {
            val cleanCount = count.coerceAtLeast(0)
            activeRemoteSessions.set(cleanCount)
            latestControllerName = controllerName
            latestActivityLabel = activityLabel
            if (cleanCount <= 0) {
                blackoutEnabled.set(false)
                instance?.synthesizer?.releaseAllPointers()
            }
            instance?.refreshOverlaysOnMain()
        }

        fun setRemoteSessionActiveCount(count: Int) {
            updateRemoteGuardState(count, latestControllerName, latestActivityLabel)
        }

        fun setBlackoutState(enabled: Boolean) {
            val active = enabled && activeRemoteSessions.get() > 0
            blackoutEnabled.set(active)
            instance?.refreshOverlaysOnMain()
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
            latestControllerName = ""
            latestActivityLabel = ""
            instance?.hideGuardOverlay()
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
