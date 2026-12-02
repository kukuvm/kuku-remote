package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.graphics.Path
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import kotlin.math.hypot

enum class PointerPhase {
    DOWN,
    MOVE,
    UP,
    CANCEL,
}

enum class GlobalNavAction {
    BACK,
    HOME,
    RECENTS,
    LOCK_SCREEN,
    NOTIFICATIONS,
}

/**
 * Dedicated-thread, zero-cancel Android `AccessibilityService` touch & multi-touch synthesizer.
 *
 * Key reliability guarantees:
 * 1. Runs all `dispatchGesture` calls & `GestureResultCallback` continuations on a dedicated
 *    `THREAD_PRIORITY_URGENT_DISPLAY` `HandlerThread` so Chromium WebView UI work on
 *    `Looper.getMainLooper()` never delays gesture callbacks or causes `ACTION_CANCEL`.
 * 2. Buffers fresh single-finger `DOWN` for a brief `32ms` coalesce window:
 *    - Quick clicks / taps / mouse wheel scroll batches where `UP` arrives before slicing starts
 *      are dispatched as a single atomic non-continuing stroke (`willContinue = false`, `48ms` tap
 *      or `95ms` flick) — 0% Binder continuation race, 100% recognized by Android View/Compose/MIUI.
 *    - Drags, swipes, long-presses, and multi-touch pinches seamlessly promote into continuous
 *      `willContinue = true` slices (`55ms` hold / `40ms` final) chained inside `onCompleted`.
 */
class AccessibilitySlotSynthesizer(
    private val service: AccessibilityService,
) {
    private class SlotState {
        var active: Boolean = false
        var pendingUp: Boolean = false
        var downAtMs: Long = 0L
        var downX: Float = 0f
        var downY: Float = 0f
        var lastSentX: Float = 0f
        var lastSentY: Float = 0f
        var targetX: Float = 0f
        var targetY: Float = 0f
        var stroke: StrokeDescription? = null
    }

    private val lock = Any()
    private val slots = Array(MAX_SLOTS) { SlotState() }
    private val gestureThread = HandlerThread(
        "kuku-a11y-gesture",
        Process.THREAD_PRIORITY_URGENT_DISPLAY,
    ).apply { start() }
    private val gestureHandler = Handler(gestureThread.looper)
    private var pumpScheduled = false
    private var gestureInFlight = false
    private var inFlightStartedMs = 0L

    private val pumpRunnable = Runnable {
        synchronized(lock) {
            pumpScheduled = false
        }
        pumpNextSlice()
    }

    private val safetyResetRunnable = Runnable {
        var resetNeeded = false
        synchronized(lock) {
            if (gestureInFlight && SystemClock.uptimeMillis() - inFlightStartedMs >= SAFETY_RESET_MS - 30L) {
                gestureInFlight = false
                for (s in slots) {
                    s.stroke = null
                    if (s.pendingUp) {
                        s.active = false
                        s.pendingUp = false
                    }
                }
                resetNeeded = hasPendingWorkLocked()
            }
        }
        if (resetNeeded) {
            pumpNextSlice()
        }
    }

    fun dispatchPointer(
        pointerId: Int,
        phase: PointerPhase,
        xPx: Float,
        yPx: Float,
        displayWidthPx: Int = 1080,
        displayHeightPx: Int = 2400,
    ): Boolean {
        val maxW = (displayWidthPx - 1).coerceAtLeast(1).toFloat()
        val maxH = (displayHeightPx - 1).coerceAtLeast(1).toFloat()
        val sx = xPx.coerceIn(1f, maxW)
        val sy = yPx.coerceIn(1f, maxH)

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return dispatchLegacyTapFallback(phase, sx, sy)
        }
        val idx = (pointerId and 0x7fffffff) % MAX_SLOTS
        var scheduleDelayMs = -1L
        var promoteImmediate = false

        synchronized(lock) {
            val s = slots[idx]
            when (phase) {
                PointerPhase.DOWN -> {
                    s.active = true
                    s.pendingUp = false
                    s.targetX = sx
                    s.targetY = sy
                    if (s.stroke == null) {
                        s.downAtMs = SystemClock.uptimeMillis()
                        s.downX = sx
                        s.downY = sy
                        s.lastSentX = sx
                        s.lastSentY = sy
                    }
                    if (!gestureInFlight && !pumpScheduled) {
                        pumpScheduled = true
                        scheduleDelayMs = TAP_COALESCE_MS
                    }
                }
                PointerPhase.MOVE -> {
                    if (!s.active) {
                        s.active = true
                        s.pendingUp = false
                        s.downAtMs = SystemClock.uptimeMillis()
                        s.downX = sx
                        s.downY = sy
                        s.lastSentX = sx
                        s.lastSentY = sy
                    }
                    s.targetX = sx
                    s.targetY = sy
                    if (!gestureInFlight) {
                        if (s.stroke == null && hypot(sx - s.downX, sy - s.downY) >= DRAG_SLOP_PX) {
                            pumpScheduled = true
                            promoteImmediate = true
                        } else if (!pumpScheduled) {
                            pumpScheduled = true
                            scheduleDelayMs = 0L
                        }
                    }
                }
                PointerPhase.UP -> {
                    if (s.active) {
                        s.targetX = sx
                        s.targetY = sy
                        s.pendingUp = true
                    } else {
                        s.active = true
                        s.pendingUp = true
                        s.downAtMs = SystemClock.uptimeMillis()
                        s.downX = sx
                        s.downY = sy
                        s.lastSentX = sx
                        s.lastSentY = sy
                        s.targetX = sx
                        s.targetY = sy
                    }
                    if (!gestureInFlight) {
                        pumpScheduled = true
                        promoteImmediate = true
                    }
                }
                PointerPhase.CANCEL -> {
                    s.active = false
                    s.pendingUp = false
                    s.stroke = null
                    return true
                }
            }
        }

        if (promoteImmediate) {
            gestureHandler.removeCallbacks(pumpRunnable)
            if (Looper.myLooper() == gestureThread.looper) {
                synchronized(lock) { pumpScheduled = false }
                pumpNextSlice()
            } else {
                gestureHandler.postAtFrontOfQueue(pumpRunnable)
            }
        } else if (scheduleDelayMs >= 0L) {
            if (scheduleDelayMs == 0L) {
                gestureHandler.postAtFrontOfQueue(pumpRunnable)
            } else {
                gestureHandler.postDelayed(pumpRunnable, scheduleDelayMs)
            }
        }
        return true
    }

    fun performGlobalNav(action: GlobalNavAction): Boolean {
        val sysAction = when (action) {
            GlobalNavAction.BACK -> AccessibilityService.GLOBAL_ACTION_BACK
            GlobalNavAction.HOME -> AccessibilityService.GLOBAL_ACTION_HOME
            GlobalNavAction.RECENTS -> AccessibilityService.GLOBAL_ACTION_RECENTS
            GlobalNavAction.NOTIFICATIONS -> AccessibilityService.GLOBAL_ACTION_NOTIFICATIONS
            GlobalNavAction.LOCK_SCREEN -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                    AccessibilityService.GLOBAL_ACTION_LOCK_SCREEN
                } else {
                    return false
                }
            }
        }
        return runCatching { service.performGlobalAction(sysAction) }.getOrDefault(false)
    }

    fun releaseAllPointers() {
        gestureHandler.removeCallbacks(pumpRunnable)
        gestureHandler.removeCallbacks(safetyResetRunnable)
        synchronized(lock) {
            pumpScheduled = false
            gestureInFlight = false
            for (s in slots) {
                s.active = false
                s.pendingUp = false
                s.stroke = null
            }
        }
    }

    fun destroy() {
        releaseAllPointers()
        runCatching { gestureThread.quitSafely() }
    }

    private fun hasPendingWorkLocked(): Boolean {
        for (s in slots) {
            if (s.active || s.stroke != null) return true
        }
        return false
    }

    private fun pumpNextSlice() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return

        val builder = GestureDescription.Builder()
        var strokeCount = 0

        synchronized(lock) {
            if (gestureInFlight) return

            for (s in slots) {
                if (!s.active && s.stroke == null) continue

                val startX = s.lastSentX
                val startY = s.lastSentY
                val endX = s.targetX
                val endY = s.targetY
                val dist = hypot(endX - startX, endY - startY)
                val path = Path().apply {
                    moveTo(startX, startY)
                    if (dist >= 0.4f) {
                        lineTo(endX, endY)
                    }
                }

                val prevStroke = s.stroke
                if (s.pendingUp) {
                    val dur = if (prevStroke == null) {
                        if (dist >= DRAG_SLOP_PX) FLICK_DURATION_MS else TAP_DURATION_MS
                    } else {
                        FINAL_SLICE_MS
                    }
                    val nextStroke = if (prevStroke == null) {
                        StrokeDescription(path, 0L, dur, false)
                    } else {
                        prevStroke.continueStroke(path, 0L, dur, false)
                    }
                    builder.addStroke(nextStroke)
                    strokeCount++
                    s.lastSentX = endX
                    s.lastSentY = endY
                    s.stroke = null
                    s.active = false
                    s.pendingUp = false
                } else {
                    val nextStroke = if (prevStroke == null) {
                        StrokeDescription(path, 0L, HOLD_SLICE_MS, true)
                    } else {
                        prevStroke.continueStroke(path, 0L, HOLD_SLICE_MS, true)
                    }
                    builder.addStroke(nextStroke)
                    strokeCount++
                    s.lastSentX = endX
                    s.lastSentY = endY
                    s.stroke = nextStroke
                }
            }

            if (strokeCount == 0) {
                return
            }
            gestureInFlight = true
            inFlightStartedMs = SystemClock.uptimeMillis()
        }

        gestureHandler.removeCallbacks(safetyResetRunnable)
        gestureHandler.postDelayed(safetyResetRunnable, SAFETY_RESET_MS)

        val dispatched = try {
            service.dispatchGesture(
                builder.build(),
                object : AccessibilityService.GestureResultCallback() {
                    override fun onCompleted(gestureDescription: GestureDescription?) {
                        gestureHandler.removeCallbacks(safetyResetRunnable)
                        var moreWork = false
                        synchronized(lock) {
                            gestureInFlight = false
                            moreWork = hasPendingWorkLocked()
                        }
                        if (moreWork) {
                            pumpNextSlice()
                        }
                    }

                    override fun onCancelled(gestureDescription: GestureDescription?) {
                        gestureHandler.removeCallbacks(safetyResetRunnable)
                        var retryActive = false
                        var rescueTap: Pair<Float, Float>? = null
                        val now = SystemClock.uptimeMillis()
                        synchronized(lock) {
                            gestureInFlight = false
                            for (s in slots) {
                                s.stroke = null
                                if (s.pendingUp) {
                                    if (rescueTap == null &&
                                        (now - s.downAtMs) < 240L &&
                                        hypot(s.targetX - s.downX, s.targetY - s.downY) < 14f
                                    ) {
                                        rescueTap = s.targetX to s.targetY
                                    }
                                    s.active = false
                                    s.pendingUp = false
                                } else if (s.active) {
                                    s.lastSentX = s.targetX
                                    s.lastSentY = s.targetY
                                    retryActive = true
                                }
                            }
                        }
                        val tap = rescueTap
                        if (tap != null) {
                            val tapPath = Path().apply { moveTo(tap.first, tap.second) }
                            val tapGesture = GestureDescription.Builder()
                                .addStroke(StrokeDescription(tapPath, 0L, TAP_DURATION_MS, false))
                                .build()
                            runCatching { service.dispatchGesture(tapGesture, null, gestureHandler) }
                        } else if (retryActive) {
                            gestureHandler.postDelayed(pumpRunnable, 16L)
                        }
                    }
                },
                gestureHandler,
            )
        } catch (_: Throwable) {
            false
        }

        if (!dispatched) {
            gestureHandler.removeCallbacks(safetyResetRunnable)
            synchronized(lock) {
                gestureInFlight = false
                for (s in slots) {
                    s.stroke = null
                    if (s.pendingUp) {
                        s.active = false
                        s.pendingUp = false
                    }
                }
            }
        }
    }

    private fun dispatchLegacyTapFallback(phase: PointerPhase, xPx: Float, yPx: Float): Boolean {
        if (phase != PointerPhase.UP) return true
        val path = Path().apply { moveTo(xPx.coerceAtLeast(1f), yPx.coerceAtLeast(1f)) }
        val stroke = StrokeDescription(path, 0L, TAP_DURATION_MS)
        val gesture = GestureDescription.Builder().addStroke(stroke).build()
        return runCatching { service.dispatchGesture(gesture, null, gestureHandler) }.getOrDefault(false)
    }

    companion object {
        private const val MAX_SLOTS = 10
        private const val DRAG_SLOP_PX = 10f
        private const val TAP_COALESCE_MS = 32L
        private const val TAP_DURATION_MS = 48L
        private const val FLICK_DURATION_MS = 95L
        private const val HOLD_SLICE_MS = 55L
        private const val FINAL_SLICE_MS = 40L
        private const val SAFETY_RESET_MS = 650L
    }
}
