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
import kotlin.math.abs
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
 * Dedicated-thread, zero-cancel Android `AccessibilityService` touch, multi-touch, and smooth
 * mouse-wheel / trackpad scroll synthesizer.
 *
 * Key reliability guarantees:
 * 1. Runs all `dispatchGesture` calls & `GestureResultCallback` continuations on a dedicated
 *    `THREAD_PRIORITY_URGENT_DISPLAY` `HandlerThread` so Chromium WebView UI work on
 *    `Looper.getMainLooper()` never delays gesture callbacks or causes `ACTION_CANCEL`.
 * 2. Coalesces rapid 120Hz `MOVE` packets through intermediate `waypoints` into smooth curved
 *    `Path` segments over `28ms` `willContinue = true` slices (interpolated at native VSync by
 *    Android's `MotionEventGenerator`) without ever cancelling in-flight strokes.
 * 3. Preserves every `UP` event even during rapid double-taps (`queuedReDown` / `queuedReUp`),
 *    and terminates cancelled strokes gracefully with `willContinue = false` so other active
 *    multi-touch fingers are never interrupted.
 * 4. Synthesizes desktop mouse wheel & trackpad `OP_INPUT_WHEEL_SCROLL` packets into continuous,
 *    pointer-anchored vertical/horizontal swipe strokes on reserved slot `SCROLL_SLOT`.
 */
class AccessibilitySlotSynthesizer(
    private val service: AccessibilityService,
) {
    private class SlotState {
        var active: Boolean = false
        var pendingUp: Boolean = false
        var queuedReDown: Boolean = false
        var queuedReUp: Boolean = false
        var queuedDownX: Float = 0f
        var queuedDownY: Float = 0f
        var downAtMs: Long = 0L
        var downX: Float = 0f
        var downY: Float = 0f
        var lastSentX: Float = 0f
        var lastSentY: Float = 0f
        var targetX: Float = 0f
        var targetY: Float = 0f
        val waypoints = ArrayDeque<Pair<Float, Float>>(MAX_WAYPOINTS_PER_SLICE)
        var stroke: StrokeDescription? = null

        fun clearAll() {
            active = false
            pendingUp = false
            queuedReDown = false
            queuedReUp = false
            waypoints.clear()
            stroke = null
        }

        fun appendWaypoint(x: Float, y: Float) {
            val ref = waypoints.lastOrNull() ?: (lastSentX to lastSentY)
            if (hypot(x - ref.first, y - ref.second) < MIN_WAYPOINT_STEP_PX) {
                return
            }
            if (waypoints.size >= MAX_WAYPOINTS_PER_SLICE) {
                waypoints.removeFirst()
            }
            waypoints.addLast(x to y)
        }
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
    private var scrollCarryDx = 0f
    private var scrollCarryDy = 0f
    private var scrollMinX = 120f
    private var scrollMaxX = 960f
    private var scrollMinY = 240f
    private var scrollMaxY = 2160f

    private val pumpRunnable = Runnable {
        synchronized(lock) {
            pumpScheduled = false
        }
        pumpNextSlice()
    }

    private val scrollIdleReleaseRunnable = Runnable {
        var shouldPump = false
        synchronized(lock) {
            val s = slots[SCROLL_SLOT]
            scrollCarryDx = 0f
            scrollCarryDy = 0f
            s.queuedReDown = false
            s.queuedReUp = false
            if (s.active && !s.pendingUp) {
                s.pendingUp = true
                if (!gestureInFlight) {
                    pumpScheduled = true
                    shouldPump = true
                }
            }
        }
        if (shouldPump) {
            pumpNextSlice()
        }
    }

    private val safetyResetRunnable = Runnable {
        var resetNeeded = false
        synchronized(lock) {
            if (gestureInFlight && SystemClock.uptimeMillis() - inFlightStartedMs >= SAFETY_RESET_MS - 30L) {
                gestureInFlight = false
                for (i in slots.indices) {
                    val s = slots[i]
                    s.stroke = null
                    s.waypoints.clear()
                    if (s.pendingUp) {
                        promoteQueuedDownOrResetLocked(i, s)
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
        val idx = (pointerId and 0x7fffffff) % USER_TOUCH_SLOTS
        var scheduleDelayMs = -1L
        var promoteImmediate = false

        synchronized(lock) {
            val s = slots[idx]
            when (phase) {
                PointerPhase.DOWN -> {
                    if (s.pendingUp) {
                        // Never overwrite an un-flushed UP! Queue the re-down cleanly for the next slice.
                        s.queuedReDown = true
                        s.queuedReUp = false
                        s.queuedDownX = sx
                        s.queuedDownY = sy
                    } else {
                        s.active = true
                        s.pendingUp = false
                        s.queuedReDown = false
                        s.queuedReUp = false
                        s.targetX = sx
                        s.targetY = sy
                        if (s.stroke == null) {
                            s.downAtMs = SystemClock.uptimeMillis()
                            s.downX = sx
                            s.downY = sy
                            s.lastSentX = sx
                            s.lastSentY = sy
                            s.waypoints.clear()
                        } else {
                            s.appendWaypoint(sx, sy)
                        }
                    }
                    if (!gestureInFlight && !pumpScheduled) {
                        pumpScheduled = true
                        scheduleDelayMs = if (s.pendingUp) 0L else TAP_COALESCE_MS
                    }
                }
                PointerPhase.MOVE -> {
                    if (s.pendingUp && s.queuedReDown) {
                        s.queuedDownX = sx
                        s.queuedDownY = sy
                    } else {
                        if (!s.active) {
                            s.active = true
                            s.pendingUp = false
                            s.downAtMs = SystemClock.uptimeMillis()
                            s.downX = sx
                            s.downY = sy
                            s.lastSentX = sx
                            s.lastSentY = sy
                            s.waypoints.clear()
                        }
                        s.appendWaypoint(sx, sy)
                        s.targetX = sx
                        s.targetY = sy
                    }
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
                    if (s.pendingUp && s.queuedReDown) {
                        s.queuedDownX = sx
                        s.queuedDownY = sy
                        s.queuedReUp = true
                    } else if (s.active) {
                        s.appendWaypoint(sx, sy)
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
                        s.waypoints.clear()
                    }
                    if (!gestureInFlight) {
                        pumpScheduled = true
                        promoteImmediate = true
                    }
                }
                PointerPhase.CANCEL -> {
                    s.queuedReDown = false
                    s.queuedReUp = false
                    s.waypoints.clear()
                    if (s.stroke != null) {
                        // Finish in-flight stroke gracefully with `willContinue = false` so Android
                        // does not cancel other concurrent multi-touch fingers!
                        s.targetX = s.lastSentX
                        s.targetY = s.lastSentY
                        s.pendingUp = true
                        if (!gestureInFlight && !pumpScheduled) {
                            pumpScheduled = true
                            promoteImmediate = true
                        }
                    } else {
                        s.clearAll()
                        return true
                    }
                }
            }
        }

        scheduleOrPromotePump(promoteImmediate, scheduleDelayMs)
        return true
    }

    fun dispatchScroll(
        anchorXPx: Float,
        anchorYPx: Float,
        deltaXPx: Float,
        deltaYPx: Float,
        displayWidthPx: Int = 1080,
        displayHeightPx: Int = 2400,
    ): Boolean {
        if (abs(deltaXPx) < 0.5f && abs(deltaYPx) < 0.5f) return true
        val dispW = displayWidthPx.coerceAtLeast(360).toFloat()
        val dispH = displayHeightPx.coerceAtLeast(360).toFloat()
        val minX = (dispW * 0.10f).coerceAtLeast(8f)
        val maxX = (dispW * 0.90f).coerceAtLeast(minX + 16f)
        val minY = (dispH * 0.12f).coerceAtLeast(8f)
        val maxY = (dispH * 0.88f).coerceAtLeast(minY + 16f)
        val ax = anchorXPx.coerceIn(minX + 16f, maxX - 16f)
        val ay = anchorYPx.coerceIn(minY + 16f, maxY - 16f)

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            val endX = (ax + deltaXPx).coerceIn(minX, maxX)
            val endY = (ay + deltaYPx).coerceIn(minY, maxY)
            val path = Path().apply {
                moveTo(ax, ay)
                lineTo(endX, endY)
            }
            val gesture = GestureDescription.Builder()
                .addStroke(StrokeDescription(path, 0L, FLICK_DURATION_MS))
                .build()
            return runCatching { service.dispatchGesture(gesture, null, gestureHandler) }.getOrDefault(false)
        }

        var promoteImmediate = false
        synchronized(lock) {
            scrollMinX = minX
            scrollMaxX = maxX
            scrollMinY = minY
            scrollMaxY = maxY
            val s = slots[SCROLL_SLOT]

            if (s.pendingUp) {
                s.queuedReDown = true
                s.queuedReUp = false
                s.queuedDownX = ax
                s.queuedDownY = ay
                scrollCarryDx = (scrollCarryDx + deltaXPx).coerceIn(-dispW * 0.75f, dispW * 0.75f)
                scrollCarryDy = (scrollCarryDy + deltaYPx).coerceIn(-dispH * 0.75f, dispH * 0.75f)
            } else if (!s.active) {
                // Compensate initial Android ViewConfiguration touchSlop (~14px) on the first slice
                val leadX = if (abs(deltaXPx) >= 1f) deltaXPx + (if (deltaXPx > 0f) 10f else -10f) else 0f
                val leadY = if (abs(deltaYPx) >= 1f) deltaYPx + (if (deltaYPx > 0f) 10f else -10f) else 0f
                val nextX = (ax + leadX).coerceIn(minX, maxX)
                val nextY = (ay + leadY).coerceIn(minY, maxY)
                s.active = true
                s.pendingUp = false
                s.queuedReDown = false
                s.queuedReUp = false
                s.downAtMs = SystemClock.uptimeMillis()
                s.downX = ax
                s.downY = ay
                s.lastSentX = ax
                s.lastSentY = ay
                s.waypoints.clear()
                s.appendWaypoint(nextX, nextY)
                s.targetX = nextX
                s.targetY = nextY
                scrollCarryDx = 0f
                scrollCarryDy = 0f
            } else {
                val rawNextX = s.targetX + deltaXPx
                val rawNextY = s.targetY + deltaYPx
                val clampedX = rawNextX.coerceIn(minX, maxX)
                val clampedY = rawNextY.coerceIn(minY, maxY)
                s.appendWaypoint(clampedX, clampedY)
                s.targetX = clampedX
                s.targetY = clampedY

                val remX = rawNextX - clampedX
                val remY = rawNextY - clampedY
                if (abs(remX) >= 4f || abs(remY) >= 4f) {
                    // Virtual finger reached scrollable edge: lift cleanly and continue from anchor!
                    s.pendingUp = true
                    s.queuedReDown = true
                    s.queuedReUp = false
                    s.queuedDownX = ax
                    s.queuedDownY = ay
                    scrollCarryDx = remX.coerceIn(-dispW * 0.6f, dispW * 0.6f)
                    scrollCarryDy = remY.coerceIn(-dispH * 0.6f, dispH * 0.6f)
                }
            }

            if (!gestureInFlight) {
                pumpScheduled = true
                promoteImmediate = true
            }
        }

        gestureHandler.removeCallbacks(scrollIdleReleaseRunnable)
        gestureHandler.postDelayed(scrollIdleReleaseRunnable, SCROLL_IDLE_RELEASE_MS)
        scheduleOrPromotePump(promoteImmediate, -1L)
        return true
    }

    private fun scheduleOrPromotePump(promoteImmediate: Boolean, scheduleDelayMs: Long) {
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
        gestureHandler.removeCallbacks(scrollIdleReleaseRunnable)
        gestureHandler.removeCallbacks(safetyResetRunnable)
        synchronized(lock) {
            pumpScheduled = false
            gestureInFlight = false
            scrollCarryDx = 0f
            scrollCarryDy = 0f
            for (s in slots) {
                s.clearAll()
            }
        }
    }

    fun destroy() {
        releaseAllPointers()
        runCatching { gestureThread.quitSafely() }
    }

    private fun hasPendingWorkLocked(): Boolean {
        for (s in slots) {
            if (s.active || s.stroke != null || s.queuedReDown) return true
        }
        return false
    }

    private fun promoteQueuedDownOrResetLocked(slotIndex: Int, s: SlotState) {
        s.stroke = null
        s.waypoints.clear()
        if (s.queuedReDown) {
            val qx = s.queuedDownX
            val qy = s.queuedDownY
            val alsoUp = s.queuedReUp
            s.queuedReDown = false
            s.queuedReUp = false
            s.active = true
            s.downAtMs = SystemClock.uptimeMillis()
            s.downX = qx
            s.downY = qy
            s.lastSentX = qx
            s.lastSentY = qy
            if (slotIndex == SCROLL_SLOT && (abs(scrollCarryDx) >= 1f || abs(scrollCarryDy) >= 1f)) {
                val nx = (qx + scrollCarryDx).coerceIn(scrollMinX, scrollMaxX)
                val ny = (qy + scrollCarryDy).coerceIn(scrollMinY, scrollMaxY)
                scrollCarryDx = 0f
                scrollCarryDy = 0f
                s.appendWaypoint(nx, ny)
                s.targetX = nx
                s.targetY = ny
                s.pendingUp = false
            } else {
                s.targetX = qx
                s.targetY = qy
                s.pendingUp = alsoUp
            }
        } else {
            s.active = false
            s.pendingUp = false
            s.queuedReUp = false
        }
    }

    private fun buildSmoothSlotPathLocked(s: SlotState): Pair<Path, Float> {
        val startX = s.lastSentX
        val startY = s.lastSentY
        val endX = s.targetX
        val endY = s.targetY
        var prevX = startX
        var prevY = startY
        var totalDist = 0f
        val path = Path().apply {
            moveTo(startX, startY)
            while (s.waypoints.isNotEmpty()) {
                val (wx, wy) = s.waypoints.removeFirst()
                val seg = hypot(wx - prevX, wy - prevY)
                if (seg >= 0.4f) {
                    lineTo(wx, wy)
                    totalDist += seg
                    prevX = wx
                    prevY = wy
                }
            }
            val tailSeg = hypot(endX - prevX, endY - prevY)
            if (tailSeg >= 0.4f) {
                lineTo(endX, endY)
                totalDist += tailSeg
            }
        }
        return path to totalDist
    }

    private fun pumpNextSlice() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return

        val builder = GestureDescription.Builder()
        var strokeCount = 0

        synchronized(lock) {
            if (gestureInFlight) return

            for (i in slots.indices) {
                val s = slots[i]
                if (!s.active && s.stroke == null) {
                    if (s.queuedReDown) {
                        promoteQueuedDownOrResetLocked(i, s)
                    } else {
                        continue
                    }
                }

                val endX = s.targetX
                val endY = s.targetY
                val (path, totalDist) = buildSmoothSlotPathLocked(s)

                val prevStroke = s.stroke
                if (s.pendingUp) {
                    val dur = if (prevStroke == null) {
                        if (totalDist >= DRAG_SLOP_PX) FLICK_DURATION_MS else TAP_DURATION_MS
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
                    promoteQueuedDownOrResetLocked(i, s)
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
                            for (i in slots.indices) {
                                val s = slots[i]
                                s.stroke = null
                                s.waypoints.clear()
                                if (s.pendingUp) {
                                    if (i != SCROLL_SLOT &&
                                        rescueTap == null &&
                                        (now - s.downAtMs) < 240L &&
                                        hypot(s.targetX - s.downX, s.targetY - s.downY) < 14f
                                    ) {
                                        rescueTap = s.targetX to s.targetY
                                    }
                                    promoteQueuedDownOrResetLocked(i, s)
                                    if (s.active) {
                                        retryActive = true
                                    }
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
                            if (retryActive) {
                                gestureHandler.postDelayed(pumpRunnable, TAP_DURATION_MS + 8L)
                            }
                        } else if (retryActive) {
                            gestureHandler.postDelayed(pumpRunnable, 12L)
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
                for (i in slots.indices) {
                    val s = slots[i]
                    s.stroke = null
                    s.waypoints.clear()
                    if (s.pendingUp) {
                        promoteQueuedDownOrResetLocked(i, s)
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
        private const val USER_TOUCH_SLOTS = 9
        private const val SCROLL_SLOT = 9
        private const val MAX_WAYPOINTS_PER_SLICE = 8
        private const val MIN_WAYPOINT_STEP_PX = 1.5f
        private const val DRAG_SLOP_PX = 10f
        private const val TAP_COALESCE_MS = 24L
        private const val TAP_DURATION_MS = 44L
        private const val FLICK_DURATION_MS = 85L
        private const val HOLD_SLICE_MS = 28L
        private const val FINAL_SLICE_MS = 24L
        private const val SCROLL_IDLE_RELEASE_MS = 90L
        private const val SAFETY_RESET_MS = 650L
    }
}
