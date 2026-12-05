/**
 * KuKu Remote Quick-Exit & Pointer-Unlock State Machine (`QuickExitController`).
 *
 * Inspects physical `KeyboardEvent.code` (`ControlLeft` / `ControlRight` / `Escape`) BEFORE
 * OS-specific HID remapping so shortcuts remain muscle-memory consistent across Windows, macOS,
 * and Linux without ever false-triggering on `Ctrl+C`, `Ctrl+Space`, `Ctrl+Click`, or `vim` `Esc`.
 */

import {
  resolveEffectiveEscDoubleTapMs,
  type StageShortcutPreferences,
} from "./stageViewportPreferences";

export type QuickExitAction =
  | { kind: "none" }
  | { kind: "unlock_ctrl"; swallowEvent: true }
  | { kind: "esc_stage1_unlock_and_arm"; swallowEvent: true; armedUntilMs: number }
  | { kind: "esc_stage2_exit_stage"; swallowEvent: true };

interface KeyTapTrack {
  candidateKey: "ctrl" | "esc" | null;
  downCode: string | null;
  downAtMs: number;
  dirtyFlag: boolean;
  lastCleanTapKey: "ctrl" | "esc" | null;
  lastCleanTapUpAtMs: number;
  swallowKeyUpCode: string | null;
  escExitArmedUntilMs: number;
}

const MAX_CLEAN_HOLD_MS = 500;
const ESC_EXIT_ARM_DURATION_MS = 3000;

function isCtrlCode(code: string): boolean {
  return code === "ControlLeft" || code === "ControlRight";
}

function isEscCode(code: string): boolean {
  return code === "Escape";
}

export class QuickExitController {
  private state: KeyTapTrack = {
    candidateKey: null,
    downCode: null,
    downAtMs: 0,
    dirtyFlag: false,
    lastCleanTapKey: null,
    lastCleanTapUpAtMs: 0,
    swallowKeyUpCode: null,
    escExitArmedUntilMs: 0,
  };

  public reset(): void {
    this.state = {
      candidateKey: null,
      downCode: null,
      downAtMs: 0,
      dirtyFlag: false,
      lastCleanTapKey: null,
      lastCleanTapUpAtMs: 0,
      swallowKeyUpCode: null,
      escExitArmedUntilMs: 0,
    };
  }

  public isEscExitArmed(nowMs = performance.now()): boolean {
    return nowMs < this.state.escExitArmedUntilMs;
  }

  public getEscExitArmedUntilMs(): number {
    return this.state.escExitArmedUntilMs;
  }

  /**
   * Marks any in-progress single-key tap as dirty whenever a mouse button click or wheel gesture
   * occurs so `Ctrl + Click` or `Ctrl + Drag` never counts as Tap #1.
   */
  public notifyPointerInteraction(): void {
    this.state.dirtyFlag = true;
    this.state.lastCleanTapKey = null;
    this.state.lastCleanTapUpAtMs = 0;
  }

  /**
   * When browser/WebView DOM Pointer Lock consumes the physical first `Esc` `keydown` and fires
   * `pointerlockchange` unexpectedly while `relativeMouseLocked` was active, treat that native
   * unlock as clean `Esc` Tap #1 so an immediate 2nd `Esc` tap within the double-tap window
   * seamlessly triggers Stage 1 (`toolbarForceRevealed` + 3s exit arming).
   */
  public recordSyntheticBrowserEscUnlock(nowMs = performance.now()): void {
    this.state.candidateKey = null;
    this.state.downCode = null;
    this.state.dirtyFlag = false;
    this.state.lastCleanTapKey = "esc";
    this.state.lastCleanTapUpAtMs = nowMs;
  }

  public handleKeyDown(
    e: {
      code: string;
      repeat: boolean;
      ctrlKey: boolean;
      shiftKey: boolean;
      altKey: boolean;
      metaKey: boolean;
    },
    context: {
      relativeMouseLocked: boolean;
      prefs: StageShortcutPreferences;
      nowMs?: number;
    }
  ): QuickExitAction {
    const now = context.nowMs ?? performance.now();
    const { code } = e;

    if (e.repeat) {
      if (this.state.downCode === code && now - this.state.downAtMs > MAX_CLEAN_HOLD_MS) {
        this.state.dirtyFlag = true;
      }
      return { kind: "none" };
    }

    const ctrlKeyTap = isCtrlCode(code);
    const escKeyTap = isEscCode(code);

    // Any unrelated key immediately dirties any in-flight tap sequence.
    if (!ctrlKeyTap && !escKeyTap) {
      this.state.dirtyFlag = true;
      this.state.candidateKey = null;
      this.state.downCode = null;
      this.state.lastCleanTapKey = null;
      this.state.lastCleanTapUpAtMs = 0;
      return { kind: "none" };
    }

    // Reject chorded modifiers (`Ctrl+Shift`, `Ctrl+Alt`, `Cmd+Ctrl`, `Shift+Esc`, etc.).
    const hasOtherMods = ctrlKeyTap
      ? e.shiftKey || e.altKey || e.metaKey
      : e.ctrlKey || e.shiftKey || e.altKey || e.metaKey;
    if (hasOtherMods) {
      this.state.dirtyFlag = true;
      this.state.candidateKey = null;
      this.state.downCode = null;
      this.state.lastCleanTapKey = null;
      this.state.lastCleanTapUpAtMs = 0;
      return { kind: "none" };
    }

    if (ctrlKeyTap) {
      const intervalMs = context.prefs.doubleTapIntervalMs;
      if (
        context.prefs.doubleTapCtrlUnlock &&
        context.relativeMouseLocked &&
        this.state.lastCleanTapKey === "ctrl" &&
        !this.state.dirtyFlag &&
        now - this.state.lastCleanTapUpAtMs <= intervalMs
      ) {
        this.state.candidateKey = null;
        this.state.downCode = null;
        this.state.lastCleanTapKey = null;
        this.state.lastCleanTapUpAtMs = 0;
        this.state.swallowKeyUpCode = code;
        return { kind: "unlock_ctrl", swallowEvent: true };
      }

      this.state.candidateKey = "ctrl";
      this.state.downCode = code;
      this.state.downAtMs = now;
      this.state.dirtyFlag = false;
      if (this.state.lastCleanTapKey !== "ctrl") {
        this.state.lastCleanTapKey = null;
        this.state.lastCleanTapUpAtMs = 0;
      }
      return { kind: "none" };
    }

    // `Escape` physical key
    const escIntervalMs = resolveEffectiveEscDoubleTapMs(context.prefs);
    // Allow slight extra slack (+90ms) when Tap #1 came from an async browser `pointerlockchange`
    const effectiveEscWindowMs = Math.max(escIntervalMs, 250);
    const armedForStage2 = now < this.state.escExitArmedUntilMs;

    if (
      context.prefs.doubleTapEscExit &&
      this.state.lastCleanTapKey === "esc" &&
      !this.state.dirtyFlag &&
      now - this.state.lastCleanTapUpAtMs <= effectiveEscWindowMs + 60 &&
      now - this.state.lastCleanTapUpAtMs <=
        (context.relativeMouseLocked ? escIntervalMs : Math.max(escIntervalMs, 310))
    ) {
      if (armedForStage2 && !context.relativeMouseLocked) {
        this.state.candidateKey = null;
        this.state.downCode = null;
        this.state.lastCleanTapKey = null;
        this.state.lastCleanTapUpAtMs = 0;
        this.state.escExitArmedUntilMs = 0;
        this.state.swallowKeyUpCode = code;
        return { kind: "esc_stage2_exit_stage", swallowEvent: true };
      }
      if (context.relativeMouseLocked || (!armedForStage2 && now - this.state.lastCleanTapUpAtMs <= 310 && this.state.downCode === null)) {
        // Note: Only enter Stage 1 when `relativeMouseLocked` is true OR when Tap #1 was a
        // synthetic browser `pointerlockchange` unlock that just cleared `relativeMouseLocked`!
        if (context.relativeMouseLocked || this.wasRecentSyntheticEscUnlock(now)) {
          const armedUntil = now + ESC_EXIT_ARM_DURATION_MS;
          this.state.candidateKey = null;
          this.state.downCode = null;
          this.state.lastCleanTapKey = null;
          this.state.lastCleanTapUpAtMs = 0;
          this.state.escExitArmedUntilMs = armedUntil;
          this.state.swallowKeyUpCode = code;
          this.syntheticEscUnlockAtMs = 0;
          return {
            kind: "esc_stage1_unlock_and_arm",
            swallowEvent: true,
            armedUntilMs: armedUntil,
          };
        }
      }
    }

    // Only track `Esc` Tap #1 if `relativeMouseLocked` is active (for Stage 1) or Stage 2 is armed!
    if (context.prefs.doubleTapEscExit && (context.relativeMouseLocked || armedForStage2)) {
      this.state.candidateKey = "esc";
      this.state.downCode = code;
      this.state.downAtMs = now;
      this.state.dirtyFlag = false;
      if (this.state.lastCleanTapKey !== "esc") {
        this.state.lastCleanTapKey = null;
        this.state.lastCleanTapUpAtMs = 0;
      }
    } else {
      this.state.candidateKey = null;
      this.state.downCode = null;
      this.state.lastCleanTapKey = null;
      this.state.lastCleanTapUpAtMs = 0;
    }

    return { kind: "none" };
  }

  private syntheticEscUnlockAtMs = 0;

  public markSyntheticBrowserEscUnlock(nowMs = performance.now()): void {
    this.syntheticEscUnlockAtMs = nowMs;
    this.recordSyntheticBrowserEscUnlock(nowMs);
  }

  private wasRecentSyntheticEscUnlock(nowMs: number): boolean {
    return this.syntheticEscUnlockAtMs > 0 && nowMs - this.syntheticEscUnlockAtMs <= 340;
  }

  /**
   * Returns `true` if the corresponding `keyup` should be swallowed (because it belonged to the
   * 2nd tap that triggered unlock or quick-exit).
   */
  public handleKeyUp(code: string, nowMs = performance.now()): boolean {
    if (this.state.swallowKeyUpCode === code) {
      this.state.swallowKeyUpCode = null;
      return true;
    }

    if (this.state.downCode === code && this.state.candidateKey !== null) {
      const heldMs = nowMs - this.state.downAtMs;
      if (!this.state.dirtyFlag && heldMs <= MAX_CLEAN_HOLD_MS) {
        this.state.lastCleanTapKey = this.state.candidateKey;
        this.state.lastCleanTapUpAtMs = nowMs;
      } else {
        this.state.lastCleanTapKey = null;
        this.state.lastCleanTapUpAtMs = 0;
      }
      this.state.candidateKey = null;
      this.state.downCode = null;
      return false;
    }

    return false;
  }
}
