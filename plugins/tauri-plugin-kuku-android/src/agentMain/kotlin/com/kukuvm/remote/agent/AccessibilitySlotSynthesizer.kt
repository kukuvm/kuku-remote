package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.graphics.Path
import android.os.Build
import android.os.Handler
import android.os.Looper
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
}

/**
 * Non-cancelling 100Hz `GestureResultCallback`-paced continuous multi-touch synthesizer
 * (`docs/08` §4.2).
 *
 * Why this architecture eliminates Android swipe/scroll stutter:
 * - Android's `AccessibilityInteractionClient` allows **at most ONE active `dispatchGesture`
 *   in flight at any instant**. Calling `dispatchGesture(continueStroke)` while the previous
 *   stroke slice is still running immediately cancels the active gesture (`ACTION_CANCEL`),
 *   shredding swipes and drags into stuttery micro-taps under normal network jitter.
 * - Here, incoming network `DOWN` / `MOVE` / `UP` packets **only update atomic target coordinates**
 *   in memory (`< 0.01ms`, zero IPC blocking) and wake the Main Looper if idle.
 * - Each `10ms` stroke slice (`100Hz`) chains seamlessly inside `GestureResultCallback.onCompleted`
 *   using `StrokeDescription.continueStroke(..., willContinue = true/false)`, guaranteeing zero
 *   mid-gesture cancellations, genuine flick momentum, long-press hold, and pinch-zoom.
 */
class AccessibilitySlotSynthesizer(
    private val service: AccessibilityService,
) {
    private class SlotState {
        var active: Boolean = false
        var pendingUp: Boolean = false
        var lastSentX: Float = 0f
        var lastSentY: Float = 0f
        var targetX: Float = 0f
        var targetY: Float = 0f
        var stroke: StrokeDescription? = null
    }

    private val lock = Any()
    private val slots = Array(MAX_SLOTS) { SlotState() }
    private val mainHandler = Handler(Looper.getMainLooper())
    private var pumpScheduled = false
    private var gestureInFlight = false
    private var inFlightStartedMs = 0L

    private val pumpRunnable = Runnable {
        synchronized(lock) {
            pumpScheduled = false
        }
        pumpNextSliceOnMain()
    }

    private val safetyResetRunnable = Runnable {
        var resetNeeded = false
        synchronized(lock) {
            if (gestureInFlight && SystemClock.uptimeMillis() - inFlightStartedMs >= 360L) {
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
            pumpNextSliceOnMain()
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
        var shouldSchedule = false

        synchronized(lock) {
            val s = slots[idx]
            when (phase) {
                PointerPhase.DOWN -> {
                    s.active = true
                    s.pendingUp = false
                    s.targetX = sx
                    s.targetY = sy
                    if (s.stroke == null) {
                        s.lastSentX = sx
                        s.lastSentY = sy
                    }
                }
                PointerPhase.MOVE -> {
                    if (!s.active) {
                        s.active = true
                        s.pendingUp = false
                        s.lastSentX = sx
                        s.lastSentY = sy
                    }
                    s.targetX = sx
                    s.targetY = sy
                }
                PointerPhase.UP -> {
                    if (s.active) {
                        s.targetX = sx
                        s.targetY = sy
                        s.pendingUp = true
                    } else {
                        s.active = true
                        s.pendingUp = true
                        s.lastSentX = sx
                        s.lastSentY = sy
                        s.targetX = sx
                        s.targetY = sy
                    }
                }
                PointerPhase.CANCEL -> {
                    s.active = false
                    s.pendingUp = false
                    s.stroke = null
                    return true
                }
            }

            if (!gestureInFlight && !pumpScheduled) {
                pumpScheduled = true
                shouldSchedule = true
            }
        }

        if (shouldSchedule) {
            if (Looper.myLooper() == Looper.getMainLooper()) {
                synchronized(lock) { pumpScheduled = false }
                pumpNextSliceOnMain()
            } else {
                mainHandler.postAtFrontOfQueue(pumpRunnable)
            }
        }
        return true
    }

    fun performGlobalNav(action: GlobalNavAction): Boolean {
        val sysAction = when (action) {
            GlobalNavAction.BACK -> AccessibilityService.GLOBAL_ACTION_BACK
            GlobalNavAction.HOME -> AccessibilityService.GLOBAL_ACTION_HOME
            GlobalNavAction.RECENTS -> AccessibilityService.GLOBAL_ACTION_RECENTS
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
        mainHandler.removeCallbacks(pumpRunnable)
        mainHandler.removeCallbacks(safetyResetRunnable)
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

    private fun hasPendingWorkLocked(): Boolean {
        for (s in slots) {
            if (s.active || s.stroke != null) return true
        }
        return false
    }

    private fun pumpNextSliceOnMain() {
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
                val path = Path().apply {
                    moveTo(startX, startY)
                    if (hypot(endX - startX, endY - startY) >= 0.4f) {
                        lineTo(endX, endY)
                    }
                }

                val prevStroke = s.stroke
                if (s.pendingUp) {
                    val dur = if (prevStroke == null) TAP_DURATION_MS else FINAL_SLICE_MS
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

        mainHandler.removeCallbacks(safetyResetRunnable)
        mainHandler.postDelayed(safetyResetRunnable, 380L)

        val dispatched = try {
            service.dispatchGesture(
                builder.build(),
                object : AccessibilityService.GestureResultCallback() {
                    override fun onCompleted(gestureDescription: GestureDescription?) {
                        mainHandler.removeCallbacks(safetyResetRunnable)
                        var moreWork = false
                        synchronized(lock) {
                            gestureInFlight = false
                            moreWork = hasPendingWorkLocked()
                        }
                        if (moreWork) {
                            pumpNextSliceOnMain()
                        }
                    }

                    override fun onCancelled(gestureDescription: GestureDescription?) {
                        mainHandler.removeCallbacks(safetyResetRunnable)
                        var retryActive = false
                        synchronized(lock) {
                            gestureInFlight = false
                            for (s in slots) {
                                s.stroke = null
                                if (s.pendingUp) {
                                    s.active = false
                                    s.pendingUp = false
                                } else if (s.active) {
                                    s.lastSentX = s.targetX
                                    s.lastSentY = s.targetY
                                    retryActive = true
                                }
                            }
                        }
                        if (retryActive) {
                            mainHandler.postDelayed(pumpRunnable, 12L)
                        }
                    }
                },
                mainHandler,
            )
        } catch (_: Throwable) {
            false
        }

        if (!dispatched) {
            mainHandler.removeCallbacks(safetyResetRunnable)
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
        val stroke = StrokeDescription(path, 0L, 28L)
        val gesture = GestureDescription.Builder().addStroke(stroke).build()
        return runCatching { service.dispatchGesture(gesture, null, mainHandler) }.getOrDefault(false)
    }

    companion object {
        private const val MAX_SLOTS = 10
        private const val HOLD_SLICE_MS = 10L
        private const val FINAL_SLICE_MS = 8L
        private const val TAP_DURATION_MS = 14L
    }
}
