package com.kukuvm.remote.agent

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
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

        val strokeToDispatch: GestureDescription.StrokeDescription = synchronized(lock) {
            when (phase) {
                PointerPhase.DOWN -> {
                    if (activeSlots.indexOfKey(pointerId) >= 0) {
                        // Close stale stroke for same slot before starting fresh.
                        val existing = activeSlots.get(pointerId)
                        val finishPath = Path().apply {
                            moveTo(existing.lastX, existing.lastY)
                            lineTo(clampedX, clampedY)
                        }
                        val closeStroke = existing.activeStroke.continueStroke(
                            finishPath,
                            0L,
                            STEP_DURATION_MS,
                            false,
                        )
                        dispatchSingleStroke(closeStroke)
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
                    val path = Path().apply {
                        moveTo(existing.lastX, existing.lastY)
                        lineTo(clampedX, clampedY)
                    }
                    existing.activeStroke.continueStroke(
                        path,
                        0L,
                        STEP_DURATION_MS,
                        false,
                    )
                }
            }
        }

        return dispatchSingleStroke(strokeToDispatch)
    }

    fun releaseAllPointers() {
        val closingStrokes = mutableListOf<GestureDescription.StrokeDescription>()
        synchronized(lock) {
            for (i in 0 until activeSlots.size()) {
                val state = activeSlots.valueAt(i)
                val path = Path().apply { moveTo(state.lastX, state.lastY) }
                closingStrokes.add(
                    state.activeStroke.continueStroke(path, 0L, STEP_DURATION_MS, false),
                )
            }
            activeSlots.clear()
        }
        closingStrokes.forEach { dispatchSingleStroke(it) }
    }

    fun performGlobalNav(action: GlobalNavAction): Boolean =
        service.performGlobalAction(action.serviceAction)

    private fun dispatchSingleStroke(stroke: GestureDescription.StrokeDescription): Boolean {
        val description = GestureDescription.Builder()
            .addStroke(stroke)
            .build()
        return service.dispatchGesture(description, null, null)
    }

    private companion object {
        const val STEP_DURATION_MS = 12L
    }
}
