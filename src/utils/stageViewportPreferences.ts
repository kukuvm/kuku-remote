/**
 * Persisted stage shortcut, panning, and minimap preferences synchronized across
 * KuKu Remote windows (`main`, `?view=vm`, `?view=settings`) via `localStorage`.
 */

export type MobileImeShortcutBarMode = "always" | "landscape_auto" | "never";

export type MobileStageOrientationMode = "auto_landscape" | "always_landscape" | "keep_portrait";

export type MobileNativeOrientationCommand =
  | "auto"
  | "auto_landscape"
  | "manual_landscape"
  | "manual_portrait"
  | "landscape"
  | "portrait";

export type CssStageRotationDeg = 0 | 90 | -90;

export function normalizeCssRotationDeg(
  val: boolean | number | null | undefined
): CssStageRotationDeg {
  if (val === -90) return -90;
  if (val === 90 || val === true) return 90;
  return 0;
}

export interface StageShortcutPreferences {
  doubleTapCtrlUnlock: boolean;
  doubleTapEscExit: boolean;
  doubleTapIntervalMs: number;
  customIntervalAdjusted: boolean;
  spacebarHandPan: boolean;
  showMinimapOnOverflow: boolean;
  /** Keep the underlying KRP session connected when exiting the remote view (excluding mobile OS backgrounding). */
  keepConnectionOnStageExit: boolean;
  /** Automatically enter OS-level Picture-in-Picture when backgrounding the mobile app during a remote session. */
  mobileAutoPipOnBackground: boolean;
  /** Intercept OS-level shortcuts (`Win`, `Alt+Tab`, `Cmd+Tab`, `Cmd+Space`, `Ctrl+Arrows`) while the remote desktop window is focused. */
  captureSystemShortcuts: boolean;
  /** Forward multi-touch trackpad gestures (pinch zoom, rotate, smart zoom, 2/3/4-finger swipes, Force Touch) directly to the remote host instead of zooming the local stage canvas. */
  trackpadGesturePassthrough: boolean;
  /** Controls visibility of the mobile IME auxiliary shortcut bar (`Esc`/`Tab`/`Ctrl`...) above the soft keyboard. */
  mobileImeShortcutBarMode: MobileImeShortcutBarMode;
  /** Default screen orientation behavior when entering a remote control session on a mobile device. */
  mobileDefaultOrientation: MobileStageOrientationMode;
}

export const STAGE_PREFS_STORAGE_KEY = "kuku.remote.stagePrefs.v2";
const LEGACY_STAGE_PREFS_STORAGE_KEY = "kuku.remote.stagePrefs.v1";
export const STAGE_PREFS_SYNC_EVENT = "kuku-stage-prefs-changed";

export const DEFAULT_STAGE_SHORTCUT_PREFS: StageShortcutPreferences = {
  doubleTapCtrlUnlock: true,
  doubleTapEscExit: true,
  doubleTapIntervalMs: 350,
  customIntervalAdjusted: false,
  spacebarHandPan: false,
  showMinimapOnOverflow: true,
  keepConnectionOnStageExit: true,
  mobileAutoPipOnBackground: true,
  captureSystemShortcuts: true,
  trackpadGesturePassthrough: true,
  mobileImeShortcutBarMode: "landscape_auto",
  mobileDefaultOrientation: "auto_landscape",
};

function getStorageSafe(): Storage | null {
  if (typeof window !== "undefined") {
    try {
      return window.localStorage ?? null;
    } catch {
      return null;
    }
  }
  if (typeof globalThis !== "undefined") {
    const desc = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
    if (desc && "value" in desc && desc.value) {
      return desc.value as Storage;
    }
  }
  return null;
}

function clampInterval(ms: unknown, fallback: number): number {
  const num = Number(ms);
  if (!Number.isFinite(num)) return fallback;
  return Math.min(500, Math.max(200, Math.round(num)));
}

export function normalizeImeShortcutBarMode(
  val: unknown,
  fallback: MobileImeShortcutBarMode
): MobileImeShortcutBarMode {
  if (val === "always" || val === "landscape_auto" || val === "never") {
    return val;
  }
  return fallback;
}

export function shouldShowMobileImeShortcutBar(
  mode: MobileImeShortcutBarMode | undefined,
  isLandscape: boolean
): boolean {
  const resolved = mode ?? "landscape_auto";
  if (resolved === "never") return false;
  if (resolved === "always") return true;
  return !isLandscape;
}

export function normalizeMobileStageOrientationMode(
  val: unknown,
  fallback: MobileStageOrientationMode
): MobileStageOrientationMode {
  if (val === "auto_landscape" || val === "always_landscape" || val === "keep_portrait") {
    return val;
  }
  return fallback;
}

/**
 * Resolves the desired mobile stage orientation command without disabling OS Auto-Rotate:
 * - `"always_landscape"` -> `"landscape"` (`+90°` & `-90°` sensor landscape)
 * - `"keep_portrait"` -> `"auto"` (starts without forcing landscape jump and follows OS Auto-Rotate `0°` / `+90°` / `-90°`)
 * - `"auto_landscape"` -> `"auto_landscape"` for wide/desktop streams (initial landscape nudge that unlocks to full
 *   `0°` / `+90°` / `-90°` OS Auto-Rotate on physical phone rotation), or `"auto"` for portrait streams.
 */
export function resolveDesiredMobileStageOrientation(params: {
  mode: MobileStageOrientationMode;
  isDesktopTarget: boolean;
  frameWidth: number;
  frameHeight: number;
  launchOrientation?: string | null;
}): "auto" | "auto_landscape" | "landscape" {
  if (params.mode === "always_landscape") return "landscape";
  if (params.mode === "keep_portrait") return "auto";

  const launch = params.launchOrientation?.trim().toLowerCase();
  if (launch === "landscape") return "auto_landscape";
  if (launch === "portrait") return "auto";

  if (params.frameWidth > 0 && params.frameHeight > 0) {
    return params.frameWidth >= params.frameHeight ? "auto_landscape" : "auto";
  }
  return params.isDesktopTarget ? "auto_landscape" : "auto";
}

function normalizeStageShortcutPreferences(
  parsed: Partial<StageShortcutPreferences>,
  preserveSpacebarHandPan: boolean
): StageShortcutPreferences {
  return {
    doubleTapCtrlUnlock:
      typeof parsed.doubleTapCtrlUnlock === "boolean"
        ? parsed.doubleTapCtrlUnlock
        : DEFAULT_STAGE_SHORTCUT_PREFS.doubleTapCtrlUnlock,
    doubleTapEscExit:
      typeof parsed.doubleTapEscExit === "boolean"
        ? parsed.doubleTapEscExit
        : DEFAULT_STAGE_SHORTCUT_PREFS.doubleTapEscExit,
    doubleTapIntervalMs: clampInterval(
      parsed.doubleTapIntervalMs,
      DEFAULT_STAGE_SHORTCUT_PREFS.doubleTapIntervalMs
    ),
    customIntervalAdjusted: Boolean(parsed.customIntervalAdjusted),
    spacebarHandPan:
      preserveSpacebarHandPan && typeof parsed.spacebarHandPan === "boolean"
        ? parsed.spacebarHandPan
        : DEFAULT_STAGE_SHORTCUT_PREFS.spacebarHandPan,
    showMinimapOnOverflow:
      typeof parsed.showMinimapOnOverflow === "boolean"
        ? parsed.showMinimapOnOverflow
        : DEFAULT_STAGE_SHORTCUT_PREFS.showMinimapOnOverflow,
    keepConnectionOnStageExit:
      typeof parsed.keepConnectionOnStageExit === "boolean"
        ? parsed.keepConnectionOnStageExit
        : DEFAULT_STAGE_SHORTCUT_PREFS.keepConnectionOnStageExit,
    mobileAutoPipOnBackground:
      typeof parsed.mobileAutoPipOnBackground === "boolean"
        ? parsed.mobileAutoPipOnBackground
        : DEFAULT_STAGE_SHORTCUT_PREFS.mobileAutoPipOnBackground,
    captureSystemShortcuts:
      typeof parsed.captureSystemShortcuts === "boolean"
        ? parsed.captureSystemShortcuts
        : DEFAULT_STAGE_SHORTCUT_PREFS.captureSystemShortcuts,
    trackpadGesturePassthrough:
      typeof parsed.trackpadGesturePassthrough === "boolean"
        ? parsed.trackpadGesturePassthrough
        : DEFAULT_STAGE_SHORTCUT_PREFS.trackpadGesturePassthrough,
    mobileImeShortcutBarMode: normalizeImeShortcutBarMode(
      parsed.mobileImeShortcutBarMode,
      DEFAULT_STAGE_SHORTCUT_PREFS.mobileImeShortcutBarMode
    ),
    mobileDefaultOrientation: normalizeMobileStageOrientationMode(
      parsed.mobileDefaultOrientation,
      DEFAULT_STAGE_SHORTCUT_PREFS.mobileDefaultOrientation
    ),
  };
}

export function loadStageShortcutPreferences(): StageShortcutPreferences {
  const storage = getStorageSafe();
  if (!storage) {
    return { ...DEFAULT_STAGE_SHORTCUT_PREFS };
  }
  try {
    const raw = storage.getItem(STAGE_PREFS_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<StageShortcutPreferences>;
      if (parsed && typeof parsed === "object") {
        return normalizeStageShortcutPreferences(parsed, true);
      }
    }
  } catch {
    // Fall through to legacy v1 or defaults if v2 payload is malformed
  }
  try {
    const legacyRaw = storage.getItem(LEGACY_STAGE_PREFS_STORAGE_KEY);
    if (!legacyRaw) return { ...DEFAULT_STAGE_SHORTCUT_PREFS };
    const legacyParsed = JSON.parse(legacyRaw) as Partial<StageShortcutPreferences>;
    if (!legacyParsed || typeof legacyParsed !== "object") {
      return { ...DEFAULT_STAGE_SHORTCUT_PREFS };
    }
    return normalizeStageShortcutPreferences(legacyParsed, false);
  } catch {
    return { ...DEFAULT_STAGE_SHORTCUT_PREFS };
  }
}

export function saveStageShortcutPreferences(
  patch: Partial<StageShortcutPreferences>
): StageShortcutPreferences {
  const current = loadStageShortcutPreferences();
  const next: StageShortcutPreferences = {
    ...current,
    ...patch,
    doubleTapIntervalMs:
      patch.doubleTapIntervalMs !== undefined
        ? clampInterval(patch.doubleTapIntervalMs, current.doubleTapIntervalMs)
        : current.doubleTapIntervalMs,
    customIntervalAdjusted:
      patch.customIntervalAdjusted !== undefined
        ? patch.customIntervalAdjusted
        : patch.doubleTapIntervalMs !== undefined
        ? true
        : current.customIntervalAdjusted,
    mobileImeShortcutBarMode:
      patch.mobileImeShortcutBarMode !== undefined
        ? normalizeImeShortcutBarMode(
            patch.mobileImeShortcutBarMode,
            current.mobileImeShortcutBarMode
          )
        : current.mobileImeShortcutBarMode,
    mobileDefaultOrientation:
      patch.mobileDefaultOrientation !== undefined
        ? normalizeMobileStageOrientationMode(
            patch.mobileDefaultOrientation,
            current.mobileDefaultOrientation
          )
        : current.mobileDefaultOrientation,
  };
  const storage = getStorageSafe();
  if (storage) {
    try {
      storage.setItem(STAGE_PREFS_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // ignore storage quota errors
    }
  }
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent(STAGE_PREFS_SYNC_EVENT, { detail: next }));
  }
  return next;
}

export function resolveEffectiveEscDoubleTapMs(prefs: StageShortcutPreferences): number {
  return prefs.customIntervalAdjusted ? prefs.doubleTapIntervalMs : 250;
}
