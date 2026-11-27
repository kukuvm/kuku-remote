package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.os.Handler
import android.os.Looper
import android.util.SparseArray

/**
 * Pointer phase matching KRP `TouchInputEvent` semantics (`0 = down`, `1 = move`, `2 = up`, `3 = cancel`).
 */
enum class PointerPhase {
    DOWN,
    MOVE,
    UP,
    CANCEL,
}

/**
 * Global navigation actions injected via Accessibility without root or ADB.
 */
enum class GlobalNavAction(val serviceAction: Int) {
    BACK(AccessibilityService.GLOBAL_ACTION_BACK),
    HOME(AccessibilityService.GLOBAL_ACTION_HOME),
    RECENTS(AccessibilityService.GLOBAL_ACTION_RECENTS),
    LOCK_SCREEN(AccessibilityService.GLOBAL_ACTION_LOCK_SCREEN),
}

/**
 * 10-slot continuous multitouch gesture synthesizer backed by [GestureDescription.StrokeDescription].
 *
 * Every active pointer slot stays alive across frames with `willContinue = true` (12ms step
 * cadence) and uses `continueStroke(...)` on MOVE/UP so held virtual joysticks and simultaneous
 * skill taps never cancel each other on non-rooted Android phones (API 29+).
 */
class AccessibilitySlotSynthesizer(
    private val service: AccessibilityService,
    private val maxSlots: Int = 10,
) {
    private data class SlotState(
        var lastX: Float,
        var lastY: Float,
        var activeStroke: GestureDescription.StrokeDescription,
    )

    private val activeSlots = SparseArray<SlotState>(maxSlots)
    private val lock = Any()
    private val mainHandler = Handler(Looper.getMainLooper())
    private var keepAliveScheduled = false

    private val keepAliveRunnable = object : Runnable {
        override fun run() {
            val builder: GestureDescription? = synchronized(lock) {
                if (activeSlots.size() == 0) {
                    keepAliveScheduled = false
                    return@synchronized null
                }
                val gesture = GestureDescription.Builder()
                for (i in 0 until activeSlots.size()) {
                    val state = activeSlots.valueAt(i)
                    val holdPath = Path().apply { moveTo(state.lastX, state.lastY) }
                    val continued = state.activeStroke.continueStroke(
                        holdPath,
                        0L,
                        STEP_DURATION_MS,
                        true,
                    )
                    state.activeStroke = continued
                    gesture.addStroke(continued)
                }
                gesture.build()
            }
            if (builder != null) {
                service.dispatchGesture(builder, null, null)
                mainHandler.postDelayed(this, STEP_DURATION_MS)
            }
        }
    }

    private fun scheduleKeepAliveLocked() {
        if (!keepAliveScheduled && activeSlots.size() > 0) {
            keepAliveScheduled = true
            mainHandler.postDelayed(keepAliveRunnable, STEP_DURATION_MS)
        }
    }

    private fun stopKeepAliveLocked() {
        if (keepAliveScheduled && activeSlots.size() == 0) {
            keepAliveScheduled = false
            mainHandler.removeCallbacks(keepAliveRunnable)
        }
    }

    fun activeSlotCount(): Int = synchronized(lock) { activeSlots.size() }

    fun dispatchPointer(
        pointerId: Int,
        phase: PointerPhase,
        xPx: Float,
        yPx: Float,
        displayWidthPx: Int,
        displayHeightPx: Int,
    ): Boolean {
        val clampedX = xPx.coerceIn(0f, (displayWidthPx - 1).coerceAtLeast(1).toFloat())
        val clampedY = yPx.coerceIn(0f, (displayHeightPx - 1).coerceAtLeast(1).toFloat())

        val description: GestureDescription = synchronized(lock) {
            val gesture = GestureDescription.Builder()
            val primaryStroke: GestureDescription.StrokeDescription = when (phase) {
                PointerPhase.DOWN -> {
                    if (activeSlots.indexOfKey(pointerId) >= 0) {
                        val existing = activeSlots.get(pointerId)
                        val finishPath = Path().apply {
                            moveTo(existing.lastX, existing.lastY)
                            lineTo(clampedX, clampedY)
                        }
                        gesture.addStroke(
                            existing.activeStroke.continueStroke(
                                finishPath,
                                0L,
                                STEP_DURATION_MS,
                                false,
                            ),
                        )
                        activeSlots.remove(pointerId)
                    } else if (activeSlots.size() >= maxSlots) {
                        return false
                    }

                    val path = Path().apply { moveTo(clampedX, clampedY) }
                    val stroke = GestureDescription.StrokeDescription(
                        path,
                        0L,
                        STEP_DURATION_MS,
                        true,
                    )
                    activeSlots.put(pointerId, SlotState(clampedX, clampedY, stroke))
                    scheduleKeepAliveLocked()
                    stroke
                }

                PointerPhase.MOVE -> {
                    val existing = activeSlots.get(pointerId) ?: return false
                    val path = Path().apply {
                        moveTo(existing.lastX, existing.lastY)
                        lineTo(clampedX, clampedY)
                    }
                    val continued = existing.activeStroke.continueStroke(
                        path,
                        0L,
                        STEP_DURATION_MS,
                        true,
                    )
                    existing.lastX = clampedX
                    existing.lastY = clampedY
                    existing.activeStroke = continued
                    continued
                }

                PointerPhase.UP, PointerPhase.CANCEL -> {
                    val existing = activeSlots.get(pointerId) ?: return false
                    activeSlots.remove(pointerId)
                    stopKeepAliveLocked()
                    val isStationaryTap = kotlin.math.abs(existing.lastX - clampedX) < 1f &&
                        kotlin.math.abs(existing.lastY - clampedY) < 1f
                    val path = Path().apply {
                        moveTo(existing.lastX, existing.lastY)
                        if (!isStationaryTap) {
                            lineTo(clampedX, clampedY)
                        }
                    }
                    existing.activeStroke.continueStroke(
                        path,
                        0L,
                        if (isStationaryTap) 1L else STEP_DURATION_MS,
                        false,
                    )
                }
            }

            gesture.addStroke(primaryStroke)
            // Advance all other held slots in the same atomic GestureDescription so they never cancel.
            for (i in 0 until activeSlots.size()) {
                val otherId = activeSlots.keyAt(i)
                if (otherId == pointerId && (phase == PointerPhase.DOWN || phase == PointerPhase.MOVE)) {
                    continue
                }
                val other = activeSlots.valueAt(i)
                val holdPath = Path().apply { moveTo(other.lastX, other.lastY) }
                val continuedOther = other.activeStroke.continueStroke(
                    holdPath,
                    0L,
                    STEP_DURATION_MS,
                    true,
                )
                other.activeStroke = continuedOther
                gesture.addStroke(continuedOther)
            }
            gesture.build()
        }

        return service.dispatchGesture(description, null, null)
    }

    fun releaseAllPointers() {
        val description: GestureDescription? = synchronized(lock) {
            if (activeSlots.size() == 0) {
                stopKeepAliveLocked()
                return@synchronized null
            }
            val gesture = GestureDescription.Builder()
            for (i in 0 until activeSlots.size()) {
                val state = activeSlots.valueAt(i)
                val path = Path().apply { moveTo(state.lastX, state.lastY) }
                gesture.addStroke(
                    state.activeStroke.continueStroke(path, 0L, STEP_DURATION_MS, false),
                )
            }
            activeSlots.clear()
            stopKeepAliveLocked()
            gesture.build()
        }
        if (description != null) {
            service.dispatchGesture(description, null, null)
        }
    }

    fun performGlobalNav(action: GlobalNavAction): Boolean =
        service.performGlobalAction(action.serviceAction)

    private companion object {
        const val STEP_DURATION_MS = 16L
    }
}
