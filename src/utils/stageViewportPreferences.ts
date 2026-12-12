/**
 * Persisted stage shortcut, panning, and minimap preferences synchronized across
 * KuKu Remote windows (`main`, `?view=vm`, `?view=settings`) via `localStorage`.
 */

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
  /** Intercept OS-level shortcuts (`Win`, `Alt+Tab`, `Win+D`, `Alt+F4`, `Ctrl+Shift+Esc`) while the remote desktop window is focused. */
  captureSystemShortcuts: boolean;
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
};

function clampInterval(ms: unknown, fallback: number): number {
  const num = Number(ms);
  if (!Number.isFinite(num)) return fallback;
  return Math.min(500, Math.max(200, Math.round(num)));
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
  };
}

export function loadStageShortcutPreferences(): StageShortcutPreferences {
  if (typeof window === "undefined") {
    return { ...DEFAULT_STAGE_SHORTCUT_PREFS };
  }
  try {
    const raw = window.localStorage.getItem(STAGE_PREFS_STORAGE_KEY);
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
    const legacyRaw = window.localStorage.getItem(LEGACY_STAGE_PREFS_STORAGE_KEY);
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
  };
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(STAGE_PREFS_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // ignore storage quota errors
    }
    window.dispatchEvent(new CustomEvent(STAGE_PREFS_SYNC_EVENT, { detail: next }));
  }
  return next;
}

export function resolveEffectiveEscDoubleTapMs(prefs: StageShortcutPreferences): number {
  return prefs.customIntervalAdjusted ? prefs.doubleTapIntervalMs : 250;
}
