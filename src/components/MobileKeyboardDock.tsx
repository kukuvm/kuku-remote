import { useCallback, useEffect, useRef, useState } from "react";
import { capturePointerSafe, triggerHapticSafe } from "../api/remote";
import type { MobileImeShortcutBarMode } from "../utils/stageViewportPreferences";

interface MobileKeyboardDockProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  open: boolean;
  isMacTarget: boolean;
  cssRotated90?: boolean | 0 | 90 | -90;
  imeShortcutBarMode?: MobileImeShortcutBarMode;
  isLandscape?: boolean;
  keyboardInsetPx: number;
  softKeyboardVisible?: boolean;
  stickyModifiers: number;
  onSetModifiers: (mask: number) => void;
  onTapHidKey: (usage: number, modifiersOverride?: number) => void;
  onHoldHidKey?: (usage: number, pressed: boolean, modifiers: number) => void;
  onDirectText: (text: string) => void;
  onObstaclePxChange?: (obstaclePx: number) => void;
  onClose: () => void;
}

interface PcKeyDef {
  top?: string;
  main: string;
  usage: number;
  span?: number;
  repeatable?: boolean;
}

const MOD_BIT_CTRL = 0x01;
const MOD_BIT_SHIFT = 0x02;
const MOD_BIT_ALT = 0x04;
const MOD_BIT_META = 0x08;

const PAGE1_ROW1: PcKeyDef[] = [
  { top: "_", main: "-", usage: 0x2d },
  { top: "+", main: "=", usage: 0x2e },
  { top: "{", main: "[", usage: 0x2f },
  { top: "}", main: "]", usage: 0x30 },
  { top: "|", main: "\\", usage: 0x31 },
  { top: ":", main: ";", usage: 0x33 },
  { top: '"', main: "'", usage: 0x34 },
  { top: "<", main: ",", usage: 0x36 },
  { top: ">", main: ".", usage: 0x37 },
  { top: "?", main: "/", usage: 0x38 },
];

const PAGE1_ROW2: PcKeyDef[] = [
  { top: "!", main: "1", usage: 0x1e },
  { top: "@", main: "2", usage: 0x1f },
  { top: "#", main: "3", usage: 0x20 },
  { top: "$", main: "4", usage: 0x21 },
  { top: "%", main: "5", usage: 0x22 },
  { top: "^", main: "6", usage: 0x23 },
  { top: "&", main: "7", usage: 0x24 },
  { top: "*", main: "8", usage: 0x25 },
  { top: "(", main: "9", usage: 0x26 },
  { top: ")", main: "0", usage: 0x27 },
];

const PAGE1_ROW3: PcKeyDef[] = [
  { main: "Q", usage: 0x14 },
  { main: "W", usage: 0x1a },
  { main: "E", usage: 0x08 },
  { main: "R", usage: 0x15 },
  { main: "T", usage: 0x17 },
  { main: "Y", usage: 0x1c },
  { main: "U", usage: 0x18 },
  { main: "I", usage: 0x0c },
  { main: "O", usage: 0x12 },
  { main: "P", usage: 0x13 },
];

const PAGE1_ROW4: PcKeyDef[] = [
  { main: "A", usage: 0x04 },
  { main: "S", usage: 0x16 },
  { main: "D", usage: 0x07 },
  { main: "F", usage: 0x09 },
  { main: "G", usage: 0x0a },
  { main: "H", usage: 0x0b },
  { main: "J", usage: 0x0d },
  { main: "K", usage: 0x0e },
  { main: "L", usage: 0x0f },
  { main: "⌫", usage: 0x2a, repeatable: true },
];

const PAGE1_ROW5: PcKeyDef[] = [
  { main: "Z", usage: 0x1d },
  { main: "X", usage: 0x1b },
  { main: "C", usage: 0x06 },
  { main: "V", usage: 0x19 },
  { main: "B", usage: 0x05 },
  { main: "N", usage: 0x11 },
  { main: "M", usage: 0x10 },
  { main: "Space", usage: 0x2c, span: 2, repeatable: true },
  { main: "Enter", usage: 0x28, span: 2 },
];

const FUNCTION_KEYS_F1_F12: PcKeyDef[] = [
  { main: "F1", usage: 0x3a },
  { main: "F2", usage: 0x3b },
  { main: "F3", usage: 0x3c },
  { main: "F4", usage: 0x3d },
  { main: "F5", usage: 0x3e },
  { main: "F6", usage: 0x3f },
  { main: "F7", usage: 0x40 },
  { main: "F8", usage: 0x41 },
  { main: "F9", usage: 0x42 },
  { main: "F10", usage: 0x43 },
  { main: "F11", usage: 0x44 },
  { main: "F12", usage: 0x45 },
];

const ARROW_KEYS_CLUSTER: PcKeyDef[] = [
  { main: "◀", usage: 0x50, repeatable: true },
  { main: "▼", usage: 0x51, repeatable: true },
  { main: "▲", usage: 0x52, repeatable: true },
  { main: "▶", usage: 0x4f, repeatable: true },
];

const PAGE2_ROWS: Array<Array<PcKeyDef | null>> = [
  [
    { main: "Esc", usage: 0x29 },
    { main: "Tab", usage: 0x2b, repeatable: true },
    { top: "~", main: "`", usage: 0x35 },
    { main: "PrtScr", usage: 0x46 },
    { main: "ScrLK", usage: 0x47 },
    { main: "Pause", usage: 0x48 },
  ],
  [
    { main: "F1", usage: 0x3a },
    { main: "F2", usage: 0x3b },
    { main: "F3", usage: 0x3c },
    { main: "Ins", usage: 0x49 },
    { main: "Home", usage: 0x4a },
    { main: "PgUp", usage: 0x4b, repeatable: true },
  ],
  [
    { main: "F4", usage: 0x3d },
    { main: "F5", usage: 0x3e },
    { main: "F6", usage: 0x3f },
    { main: "Del", usage: 0x4c, repeatable: true },
    { main: "End", usage: 0x4d },
    { main: "PgDn", usage: 0x4e, repeatable: true },
  ],
  [
    { main: "F7", usage: 0x40 },
    { main: "F8", usage: 0x41 },
    { main: "F9", usage: 0x42 },
    { main: "Caps", usage: 0x39 },
    { main: "▲", usage: 0x52, repeatable: true },
    null,
  ],
  [
    { main: "F10", usage: 0x43 },
    { main: "F11", usage: 0x44 },
    { main: "F12", usage: 0x45 },
    { main: "◀", usage: 0x50, repeatable: true },
    { main: "▼", usage: 0x51, repeatable: true },
    { main: "▶", usage: 0x4f, repeatable: true },
  ],
];

const IME_SENTINEL = "\u200B\u200B";

const SHIFTED_SYMBOL_TO_HID: Record<string, number> = {
  "!": 0x1e,
  "@": 0x1f,
  "#": 0x20,
  $: 0x21,
  "%": 0x22,
  "^": 0x23,
  "&": 0x24,
  "*": 0x25,
  "(": 0x26,
  ")": 0x27,
  _: 0x2d,
  "+": 0x2e,
  "{": 0x2f,
  "}": 0x30,
  "|": 0x31,
  ":": 0x33,
  '"': 0x34,
  "~": 0x35,
  "<": 0x36,
  ">": 0x37,
  "?": 0x38,
};

const UNSHIFTED_SYMBOL_TO_HID: Record<string, number> = {
  "-": 0x2d,
  "=": 0x2e,
  "[": 0x2f,
  "]": 0x30,
  "\\": 0x31,
  ";": 0x33,
  "'": 0x34,
  "`": 0x35,
  ",": 0x36,
  ".": 0x37,
  "/": 0x38,
  " ": 0x2c,
  "\t": 0x2b,
  "\n": 0x28,
  "\r": 0x28,
};

/**
 * Maps a single ASCII character typed on the native iOS/Android soft keyboard while a desktop
 * modifier (`Ctrl` / `Alt` / `Cmd/Win`) is latched into a USB HID Usage Page `0x07` keystroke.
 */
function mapAsciiCharToHidChord(ch: string): { usage: number; extraMod: number } | null {
  if (ch.length !== 1) return null;
  const code = ch.charCodeAt(0);
  if (code >= 97 && code <= 122) {
    return { usage: 0x04 + (code - 97), extraMod: 0 };
  }
  if (code >= 65 && code <= 90) {
    return { usage: 0x04 + (code - 65), extraMod: MOD_BIT_SHIFT };
  }
  if (code === 48) {
    return { usage: 0x27, extraMod: 0 };
  }
  if (code >= 49 && code <= 57) {
    return { usage: 0x1e + (code - 49), extraMod: 0 };
  }
  const unshifted = UNSHIFTED_SYMBOL_TO_HID[ch];
  if (unshifted !== undefined) {
    return { usage: unshifted, extraMod: 0 };
  }
  const shifted = SHIFTED_SYMBOL_TO_HID[ch];
  if (shifted !== undefined) {
    return { usage: shifted, extraMod: MOD_BIT_SHIFT };
  }
  return null;
}

/**
 * Maps DOM `KeyboardEvent.key` for attached iPad Magic Keyboard / Bluetooth Keyboard navigation
 * and function keys while the Direct-IME capture surface is focused.
 */
function mapDomSpecialKeyToHid(key: string): number | null {
  switch (key) {
    case "Escape":
      return 0x29;
    case "Tab":
      return 0x2b;
    case "Delete":
      return 0x4c;
    case "Insert":
      return 0x49;
    case "Home":
      return 0x4a;
    case "End":
      return 0x4d;
    case "PageUp":
      return 0x4b;
    case "PageDown":
      return 0x4e;
    case "ArrowRight":
      return 0x4f;
    case "ArrowLeft":
      return 0x50;
    case "ArrowDown":
      return 0x51;
    case "ArrowUp":
      return 0x52;
    case "Meta":
    case "OS":
    case "Super":
    case "Win":
      return 0xe3;
    default: {
      if (key.startsWith("F") && key.length <= 3) {
        const fnNum = Number(key.slice(1));
        if (Number.isInteger(fnNum) && fnNum >= 1 && fnNum <= 12) {
          return 0x3a + (fnNum - 1);
        }
      }
      return null;
    }
  }
}

/**
 * Commercial-grade mobile & 120Hz ProMotion iPadOS Virtual Keyboard Dock (`docs/08` §6.3, `docs/kuku-remote/ui-spec.md` §3.2):
 * - Deduplicated WebKit (`WKWebView`) & Blink CJK/Pinyin IME composition pipeline (`onCompositionStart` /
 *   `onCompositionEnd` microtask drain) that never double-sends committed candidates or leaks raw Pinyin letters.
 * - Non-blurring Quick Desktop Strip above the native OS soft keyboard (`Esc`, `Tab`, `Ctrl`, `Alt/Option`,
 *   `Win/⌘`, `Shift`, auto-repeating `◀ ▼ ▲ ▶`, `Del`, `F1..F12`) + chord translation when typing on OS IME.
 * - Multi-touch modifier hold + one-shot Combo Mode + responsive single-view iPad Pro wide layout (`>= 700px`).
 * - Real-time `visualViewport` overlap & `env(safe-area-inset-*)` adaptation across iPhone & iPadOS modes.
 */
export function MobileKeyboardDock(props: MobileKeyboardDockProps) {
  const {
    t,
    open,
    isMacTarget,
    cssRotated90 = false,
    imeShortcutBarMode = "landscape_auto",
    isLandscape = false,
    keyboardInsetPx,
    softKeyboardVisible = false,
    stickyModifiers,
    onSetModifiers,
    onTapHidKey,
    onHoldHidKey,
    onDirectText,
    onObstaclePxChange,
    onClose,
  } = props;
  const cssRotDeg =
    cssRotated90 === -90 ? -90 : cssRotated90 === 90 || cssRotated90 === true ? 90 : 0;
  const isCssRotated = cssRotDeg !== 0;

  const [tab, setTab] = useState<"ime" | "shortcuts" | "pc">("ime");
  const [pcPage, setPcPage] = useState<0 | 1>(0);
  const [comboMode, setComboMode] = useState(false);
  const [imeFnExpanded, setImeFnExpanded] = useState(false);
  const [heldModMask, setHeldModMask] = useState(0);
  const [measuredVvInsetPx, setMeasuredVvInsetPx] = useState(0);
  const [isWideTabletDeck, setIsWideTabletDeck] = useState(false);
  const [isCompactLandscapeDeck, setIsCompactLandscapeDeck] = useState(false);

  const effectiveLandscape = Boolean(isLandscape || isCompactLandscapeDeck);
  const showInlineImeShortcuts =
    imeShortcutBarMode === "always" ||
    (imeShortcutBarMode !== "never" && !effectiveLandscape);

  const dockRootRef = useRef<HTMLDivElement | null>(null);
  const imeRef = useRef<HTMLTextAreaElement | null>(null);

  // CJK / Pinyin IME state machine refs (prevents iOS WKWebView compositionend + input double-send)
  const composingRef = useRef(false);
  const compositionDrainQueuedRef = useRef(false);
  const pendingCompositionDataRef = useRef("");
  const justEndedCompositionAtRef = useRef(0);
  const lastBackspaceKeyDownAtRef = useRef(0);

  // Pointer & auto-repeat state refs
  const swipeStartXRef = useRef<number | null>(null);
  const swipeStartYRef = useRef<number | null>(null);
  const repeatDelayTimerRef = useRef<number>(0);
  const repeatTickTimerRef = useRef<number>(0);
  const activeRepeatPointerIdRef = useRef<number | null>(null);
  const repeatOriginRectRef = useRef<DOMRect | null>(null);

  // Multi-touch held modifier state refs
  const heldModMaskRef = useRef(0);
  const chordConsumedWhileModHeldRef = useRef(false);
  const stickyModifiersRef = useRef(stickyModifiers);
  stickyModifiersRef.current = stickyModifiers;
  const comboModeRef = useRef(comboMode);
  comboModeRef.current = comboMode;

  const onTapHidKeyRef = useRef(onTapHidKey);
  onTapHidKeyRef.current = onTapHidKey;
  const onSetModifiersRef = useRef(onSetModifiers);
  onSetModifiersRef.current = onSetModifiers;
  const onHoldHidKeyRef = useRef(onHoldHidKey);
  onHoldHidKeyRef.current = onHoldHidKey;

  const stopKeyRepeat = useCallback(() => {
    if (repeatDelayTimerRef.current) {
      window.clearTimeout(repeatDelayTimerRef.current);
      repeatDelayTimerRef.current = 0;
    }
    if (repeatTickTimerRef.current) {
      window.clearTimeout(repeatTickTimerRef.current);
      repeatTickTimerRef.current = 0;
    }
    activeRepeatPointerIdRef.current = null;
    repeatOriginRectRef.current = null;
  }, []);

  const releaseAllHeldModifiers = useCallback(() => {
    const prev = heldModMaskRef.current;
    if (prev === 0) return;
    heldModMaskRef.current = 0;
    setHeldModMask(0);
    chordConsumedWhileModHeldRef.current = false;
    const holdCb = onHoldHidKeyRef.current;
    if (holdCb) {
      if (prev & MOD_BIT_CTRL) holdCb(0xe0, false, 0);
      if (prev & MOD_BIT_SHIFT) holdCb(0xe1, false, 0);
      if (prev & MOD_BIT_ALT) holdCb(0xe2, false, 0);
      if (prev & MOD_BIT_META) holdCb(0xe3, false, 0);
    }
    if (!comboModeRef.current) {
      onSetModifiersRef.current(0);
    }
  }, []);

  useEffect(() => {
    const handleGlobalInterrupt = () => {
      stopKeyRepeat();
      releaseAllHeldModifiers();
    };
    const handleVisibility = () => {
      if (document.visibilityState !== "visible") {
        handleGlobalInterrupt();
      }
    };
    window.addEventListener("blur", handleGlobalInterrupt);
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      stopKeyRepeat();
      releaseAllHeldModifiers();
      window.removeEventListener("blur", handleGlobalInterrupt);
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [stopKeyRepeat, releaseAllHeldModifiers]);

  const resetImeSentinel = useCallback(() => {
    const el = imeRef.current;
    if (!el) return;
    if (el.value !== IME_SENTINEL) {
      el.value = IME_SENTINEL;
    }
    try {
      el.setSelectionRange(IME_SENTINEL.length, IME_SENTINEL.length);
    } catch {
      // ignore on older WebViews
    }
  }, []);

  const focusHiddenIme = useCallback(() => {
    const el = imeRef.current;
    if (!el) return;
    composingRef.current = false;
    pendingCompositionDataRef.current = "";
    el.value = IME_SENTINEL;
    el.focus({ preventScroll: true });
    try {
      el.setSelectionRange(IME_SENTINEL.length, IME_SENTINEL.length);
    } catch {
      // ignore on older WebViews
    }
  }, []);

  useEffect(() => {
    if (showInlineImeShortcuts && tab === "shortcuts") {
      setTab("ime");
    }
    if (!showInlineImeShortcuts && imeFnExpanded) {
      setImeFnExpanded(false);
    }
  }, [showInlineImeShortcuts, tab, imeFnExpanded]);

  useEffect(() => {
    if (!open) {
      stopKeyRepeat();
      releaseAllHeldModifiers();
      setComboMode(false);
      setImeFnExpanded(false);
      setMeasuredVvInsetPx(0);
      composingRef.current = false;
      pendingCompositionDataRef.current = "";
      if (stickyModifiersRef.current !== 0) {
        onSetModifiersRef.current(0);
      }
      onObstaclePxChange?.(0);
      imeRef.current?.blur();
      return;
    }
    if (tab === "ime") {
      const id = window.setTimeout(focusHiddenIme, 35);
      return () => window.clearTimeout(id);
    }
    imeRef.current?.blur();
    return undefined;
  }, [open, tab, focusHiddenIme, onObstaclePxChange, releaseAllHeldModifiers, stopKeyRepeat]);

  // Real-time `visualViewport` keyboard/QuickType height & iPad wide-layout observer
  useEffect(() => {
    if (!open) return undefined;
    const vv = window.visualViewport;
    let rafId = 0;

    const measureViewportAndDeck = () => {
      rafId = 0;
      const dockEl = dockRootRef.current;
      const parentEl = (dockEl?.offsetParent as HTMLElement | null) ?? document.documentElement;
      const parentRect = parentEl.getBoundingClientRect();
      const availWidth = isCssRotated ? parentRect.height : parentRect.width;
      const availHeight = isCssRotated ? parentRect.width : parentRect.height;
      // Landscape phones (height < 520px) must keep compact mobile keyboard, never tall tablet deck!
      setIsWideTabletDeck(availWidth >= 700 && availHeight >= 520);
      setIsCompactLandscapeDeck(availWidth > availHeight && availHeight > 0 && availHeight < 520);

      // Prevent iOS WKWebView from shifting document scroll when hidden textarea is focused
      if (tab === "ime" && (window.scrollY !== 0 || window.scrollX !== 0)) {
        window.scrollTo(0, 0);
      }

      if (!vv) {
        setMeasuredVvInsetPx(0);
        return;
      }

      const vvBottom = vv.offsetTop + vv.height;
      const rawOverlap = Math.max(0, Math.round(parentRect.bottom - vvBottom));
      const maxSafeInset = Math.max(
        0,
        Math.round((isCssRotated ? parentRect.width : parentRect.height) - 64)
      );
      // Captures both full docked iPhone/iPad keyboards AND iPadOS 44–55px QuickType predictive bars
      const clampedOverlap = rawOverlap > 8 ? Math.min(rawOverlap, maxSafeInset) : 0;
      setMeasuredVvInsetPx((prev) => (prev === clampedOverlap ? prev : clampedOverlap));
    };

    const scheduleMeasure = () => {
      if (rafId !== 0) return;
      rafId = window.requestAnimationFrame(measureViewportAndDeck);
    };

    measureViewportAndDeck();
    vv?.addEventListener("resize", scheduleMeasure);
    vv?.addEventListener("scroll", scheduleMeasure);
    window.addEventListener("resize", scheduleMeasure, { passive: true });
    window.addEventListener("orientationchange", scheduleMeasure);

    return () => {
      if (rafId !== 0) {
        window.cancelAnimationFrame(rafId);
      }
      vv?.removeEventListener("resize", scheduleMeasure);
      vv?.removeEventListener("scroll", scheduleMeasure);
      window.removeEventListener("resize", scheduleMeasure);
      window.removeEventListener("orientationchange", scheduleMeasure);
    };
  }, [open, tab, cssRotated90]);

  const effectiveKeyboardInsetPx =
    tab === "ime" ? Math.max(0, keyboardInsetPx > 0 ? keyboardInsetPx : measuredVvInsetPx) : 0;

  useEffect(() => {
    if (!onObstaclePxChange) return undefined;
    if (!open) {
      onObstaclePxChange(0);
      return undefined;
    }
    const syncObstacle = () => {
      const dockEl = dockRootRef.current;
      const rect = dockEl ? dockEl.getBoundingClientRect() : null;
      const dockH = rect ? Math.round(isCssRotated ? rect.width : rect.height) : 74;
      onObstaclePxChange(effectiveKeyboardInsetPx + dockH);
    };
    syncObstacle();
    let ro: ResizeObserver | null = null;
    let obstacleRaf = 0;
    if (typeof ResizeObserver !== "undefined" && dockRootRef.current) {
      ro = new ResizeObserver(() => {
        if (obstacleRaf) return;
        obstacleRaf = window.requestAnimationFrame(() => {
          obstacleRaf = 0;
          syncObstacle();
        });
      });
      ro.observe(dockRootRef.current);
    }
    return () => {
      if (obstacleRaf) window.cancelAnimationFrame(obstacleRaf);
      ro?.disconnect();
    };
  }, [
    open,
    tab,
    showInlineImeShortcuts,
    effectiveLandscape,
    effectiveKeyboardInsetPx,
    pcPage,
    imeFnExpanded,
    isWideTabletDeck,
    cssRotated90,
    onObstaclePxChange,
  ]);

  if (!open) return null;

  const dispatchTextOrModifiedChord = (text: string) => {
    if (!text) return;
    const activeMods = (comboMode ? stickyModifiers : stickyModifiers) | heldModMaskRef.current;
    if (activeMods !== 0 && text.length === 1) {
      const chord = mapAsciiCharToHidChord(text);
      if (chord) {
        chordConsumedWhileModHeldRef.current = true;
        onTapHidKey(chord.usage, activeMods | chord.extraMod);
        if (stickyModifiers !== 0 || comboMode) {
          onSetModifiers(heldModMaskRef.current);
          setComboMode(false);
        }
        return;
      }
    }
    if (text === "\n" || text === "\r\n") {
      onTapHidKey(0x28, activeMods);
      if (stickyModifiers !== 0 || comboMode) {
        onSetModifiers(heldModMaskRef.current);
        setComboMode(false);
      }
      return;
    }
    onDirectText(text);
  };

  /**
   * Single-source-of-truth IME commit drain:
   * On iOS `WKWebView`, `compositionend` fires BEFORE the final `input` (`onChange`) event, whereas
   * on Blink `input` fires before `compositionend`. Draining `el.value` once and resetting to
   * `IME_SENTINEL` ensures whichever callback runs second sees an empty sentinel and never double-sends.
   */
  const drainImeTextareaValue = (fallbackCommitted?: string) => {
    const el = imeRef.current;
    if (!el || composingRef.current) return;

    const raw = el.value;
    if (raw.length < IME_SENTINEL.length && !raw.replace(/\u200B/g, "")) {
      if (performance.now() - lastBackspaceKeyDownAtRef.current > 28) {
        const deletedCount = Math.max(1, IME_SENTINEL.length - raw.length);
        for (let i = 0; i < deletedCount; i++) {
          onTapHidKey(0x2a, heldModMaskRef.current);
        }
      }
      resetImeSentinel();
      pendingCompositionDataRef.current = "";
      return;
    }

    const clean = raw.replace(/\u200B/g, "");
    const payload = clean || fallbackCommitted || "";
    pendingCompositionDataRef.current = "";
    resetImeSentinel();

    if (payload) {
      dispatchTextOrModifiedChord(payload);
    }
  };

  const startAutoRepeat = (usage: number) => {
    stopKeyRepeat();
    let repeatCount = 0;
    const scheduleNextTick = () => {
      const intervalMs = repeatCount >= 8 ? 36 : 55;
      repeatTickTimerRef.current = window.setTimeout(() => {
        repeatCount += 1;
        // Preserve physically held modifiers (e.g. Shift+Arrow selection, Ctrl/Opt+Arrow word jump)
        onTapHidKeyRef.current(usage, heldModMaskRef.current);
        scheduleNextTick();
      }, intervalMs);
    };
    repeatDelayTimerRef.current = window.setTimeout(scheduleNextTick, 280);
  };

  const triggerKeyPress = (usage: number) => {
    triggerHapticSafe("light");
    const latchedMods = comboMode ? stickyModifiers : stickyModifiers;
    const activeMods = latchedMods | heldModMaskRef.current;
    if (heldModMaskRef.current !== 0) {
      chordConsumedWhileModHeldRef.current = true;
    }
    onTapHidKey(usage, activeMods);
    // Single-use latched modifiers: clear sticky/combo latch right after 1 chord while keeping
    // any physically held multi-touch modifier finger active.
    if (comboMode || stickyModifiers !== heldModMaskRef.current) {
      onSetModifiers(heldModMaskRef.current);
      if (comboMode) {
        setComboMode(false);
      }
    }
  };

  const toggleImeQuickModifier = (bit: number) => {
    triggerHapticSafe("medium");
    const next = stickyModifiers ^ bit;
    onSetModifiers(next);
  };

  const handlePcModifierPointerDown = (
    e: React.PointerEvent<HTMLButtonElement>,
    bit: number,
    standaloneUsage: number
  ) => {
    e.stopPropagation();
    e.preventDefault();
    triggerHapticSafe("medium");

    if (comboMode) {
      const next = stickyModifiers ^ bit;
      onSetModifiers(next);
      return;
    }

    capturePointerSafe(e.currentTarget, e.pointerId);
    if ((heldModMaskRef.current & bit) === 0) {
      chordConsumedWhileModHeldRef.current = false;
      const nextHeld = heldModMaskRef.current | bit;
      heldModMaskRef.current = nextHeld;
      setHeldModMask(nextHeld);
      onHoldHidKey?.(standaloneUsage, true, nextHeld);
      onSetModifiers(stickyModifiers | nextHeld);
    }
  };

  const handlePcModifierPointerUp = (
    e: React.PointerEvent<HTMLButtonElement>,
    bit: number,
    standaloneUsage: number
  ) => {
    e.stopPropagation();
    if (comboMode) return;
    if ((heldModMaskRef.current & bit) === 0) return;

    const wasChordUsed = chordConsumedWhileModHeldRef.current;
    const nextHeld = heldModMaskRef.current & ~bit;
    heldModMaskRef.current = nextHeld;
    setHeldModMask(nextHeld);
    if (nextHeld === 0) {
      chordConsumedWhileModHeldRef.current = false;
    }
    onHoldHidKey?.(standaloneUsage, false, nextHeld);
    onSetModifiers(nextHeld);

    // Quick standalone tap without chord (e.g. Win opens Start Menu, Shift switches remote IME)
    if (!wasChordUsed) {
      onTapHidKey(standaloneUsage, 0);
    }
  };

  const handlePcModifierPointerCancel = (bit: number, standaloneUsage: number) => {
    if ((heldModMaskRef.current & bit) === 0) return;
    const nextHeld = heldModMaskRef.current & ~bit;
    heldModMaskRef.current = nextHeld;
    setHeldModMask(nextHeld);
    if (nextHeld === 0) {
      chordConsumedWhileModHeldRef.current = false;
    }
    onHoldHidKey?.(standaloneUsage, false, nextHeld);
    if (!comboMode) {
      onSetModifiers(nextHeld);
    }
  };

  const bindRepeatablePointerHandlers = (key: PcKeyDef) => ({
    onPointerDown: (e: React.PointerEvent<HTMLButtonElement>) => {
      e.stopPropagation();
      e.preventDefault();
      stopKeyRepeat();
      triggerKeyPress(key.usage);
      if (key.repeatable) {
        activeRepeatPointerIdRef.current = e.pointerId;
        repeatOriginRectRef.current = e.currentTarget.getBoundingClientRect();
        capturePointerSafe(e.currentTarget, e.pointerId);
        startAutoRepeat(key.usage);
      }
    },
    onPointerMove: (e: React.PointerEvent<HTMLButtonElement>) => {
      if (activeRepeatPointerIdRef.current !== e.pointerId) return;
      const rect = repeatOriginRectRef.current;
      if (!rect) return;
      const slop = 24;
      if (
        e.clientX < rect.left - slop ||
        e.clientX > rect.right + slop ||
        e.clientY < rect.top - slop ||
        e.clientY > rect.bottom + slop
      ) {
        stopKeyRepeat();
      }
    },
    onPointerUp: (e: React.PointerEvent<HTMLButtonElement>) => {
      e.stopPropagation();
      stopKeyRepeat();
    },
    onPointerCancel: () => stopKeyRepeat(),
    onLostPointerCapture: () => stopKeyRepeat(),
  });

  const renderPcKey = (key: PcKeyDef, extraStyle?: React.CSSProperties) => (
    <button
      key={`${key.main}-${key.usage}`}
      type="button"
      className="kr-kuku-pckey"
      style={extraStyle}
      {...bindRepeatablePointerHandlers(key)}
    >
      {key.top && <span className="kr-kuku-pckey-top">{key.top}</span>}
      <span className="kr-kuku-pckey-main">{key.main}</span>
    </button>
  );

  const imeActive = Boolean(softKeyboardVisible || effectiveKeyboardInsetPx > 0);
  const activeVisualModMask = (comboMode ? stickyModifiers : stickyModifiers) | heldModMask;

  const quickBarBtnBaseStyle: React.CSSProperties = {
    height: 30,
    minWidth: 0,
    padding: "0 2px",
    borderRadius: 7,
    border: "1px solid rgba(255, 255, 255, 0.14)",
    background: "rgba(45, 48, 60, 0.68)",
    color: "#f4f4f5",
    fontSize: 11.5,
    fontWeight: 600,
    display: "inline-flex",
    alignItems: "center",
    justifyContent: "center",
    cursor: "pointer",
    userSelect: "none",
    WebkitUserSelect: "none",
    touchAction: "manipulation",
    whiteSpace: "nowrap",
  };

  const quickBarModActiveStyle: React.CSSProperties = {
    ...quickBarBtnBaseStyle,
    background: "var(--accent-btn-grad, #2563eb)",
    borderColor: "var(--accent-border, rgba(96, 165, 250, 0.75))",
    color: "var(--accent-btn-text, #ffffff)",
  };

  return (
    <div
      ref={dockRootRef}
      className="kr-kuku-kbd-dock kr-kuku-floating-ctl"
      style={{
        position: "absolute",
        left:
          tab === "ime" && effectiveKeyboardInsetPx > 0 && cssRotDeg === -90
            ? `${effectiveKeyboardInsetPx}px`
            : 0,
        right:
          tab === "ime" && effectiveKeyboardInsetPx > 0 && cssRotDeg === 90
            ? `${effectiveKeyboardInsetPx}px`
            : 0,
        bottom:
          tab === "ime" && effectiveKeyboardInsetPx > 0 && !isCssRotated
            ? `${effectiveKeyboardInsetPx}px`
            : 0,
        maxHeight: isCompactLandscapeDeck && tab !== "ime" ? "62vh" : undefined,
        overflowY: isCompactLandscapeDeck && tab !== "ime" ? "auto" : undefined,
        zIndex: 32,
        paddingLeft: "max(var(--kr-stage-safe-left, var(--kuku-safe-left, 0px)), env(safe-area-inset-left, 0px))",
        paddingRight: "max(var(--kr-stage-safe-right, var(--kuku-safe-right, 0px)), env(safe-area-inset-right, 0px))",
        paddingBottom:
          tab === "ime" && imeActive
            ? 0
            : "max(var(--kr-stage-safe-bottom, var(--kuku-safe-bottom, 0px)), env(safe-area-inset-bottom, 0px))",
      }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      {/* Hidden Direct-Streaming OS IME Capture Surface (anchored near top so iOS WKWebView never scrolls) */}
      <textarea
        ref={imeRef}
        rows={1}
        aria-label="Direct IME Input"
        inputMode="text"
        enterKeyHint="enter"
        autoCapitalize="none"
        autoCorrect="off"
        autoComplete="off"
        spellCheck={false}
        defaultValue={IME_SENTINEL}
        style={{
          position: "fixed",
          left: 16,
          top: 8,
          width: 1,
          height: 1,
          fontSize: 16,
          opacity: 0.01,
          padding: 0,
          border: "none",
          outline: "none",
          background: "transparent",
          color: "transparent",
          caretColor: "transparent",
          resize: "none",
          pointerEvents: "none",
          zIndex: -1,
        }}
        onCompositionStart={() => {
          composingRef.current = true;
          pendingCompositionDataRef.current = "";
        }}
        onCompositionUpdate={(e) => {
          composingRef.current = true;
          if (e.data) {
            pendingCompositionDataRef.current = e.data;
          }
        }}
        onCompositionEnd={(e) => {
          composingRef.current = false;
          justEndedCompositionAtRef.current = performance.now();
          const committedFromEvent = e.data || pendingCompositionDataRef.current;
          pendingCompositionDataRef.current = committedFromEvent;
          if (!compositionDrainQueuedRef.current) {
            compositionDrainQueuedRef.current = true;
            queueMicrotask(() => {
              compositionDrainQueuedRef.current = false;
              drainImeTextareaValue(pendingCompositionDataRef.current);
            });
          }
        }}
        onChange={(e) => {
          const nativeEv = e.nativeEvent as InputEvent | undefined;
          if (composingRef.current || nativeEv?.isComposing) {
            return;
          }
          drainImeTextareaValue();
        }}
        onKeyDown={(e) => {
          if (composingRef.current || e.nativeEvent.isComposing || e.keyCode === 229) {
            return;
          }
          const sinceCompEndMs = performance.now() - justEndedCompositionAtRef.current;

          if (e.key === "Backspace") {
            if (sinceCompEndMs < 36) return;
            const clean = e.currentTarget.value.replace(/\u200B/g, "");
            if (!clean) {
              e.preventDefault();
              lastBackspaceKeyDownAtRef.current = performance.now();
              onTapHidKey(0x2a, stickyModifiers | heldModMaskRef.current);
              if (stickyModifiers !== 0) onSetModifiers(0);
              resetImeSentinel();
            }
            return;
          }

          if (e.key === "Enter") {
            if (sinceCompEndMs < 36) return;
            e.preventDefault();
            const clean = e.currentTarget.value.replace(/\u200B/g, "");
            if (clean) {
              onDirectText(clean);
            }
            const enterMods =
              (e.shiftKey ? MOD_BIT_SHIFT : 0) |
              (e.ctrlKey ? MOD_BIT_CTRL : 0) |
              (e.altKey ? MOD_BIT_ALT : 0) |
              (e.metaKey ? MOD_BIT_META : 0) |
              stickyModifiers |
              heldModMaskRef.current;
            onTapHidKey(0x28, enterMods);
            if (stickyModifiers !== 0) onSetModifiers(0);
            resetImeSentinel();
            return;
          }

          const hwMods =
            (e.ctrlKey ? MOD_BIT_CTRL : 0) |
            (e.shiftKey ? MOD_BIT_SHIFT : 0) |
            (e.altKey ? MOD_BIT_ALT : 0) |
            (e.metaKey ? MOD_BIT_META : 0) |
            stickyModifiers |
            heldModMaskRef.current;

          const specialHid = mapDomSpecialKeyToHid(e.key);
          if (specialHid !== null) {
            e.preventDefault();
            onTapHidKey(specialHid, hwMods);
            if (stickyModifiers !== 0) onSetModifiers(0);
            return;
          }

          if ((e.ctrlKey || e.altKey || e.metaKey) && e.key.length === 1) {
            const chord = mapAsciiCharToHidChord(e.key);
            if (chord) {
              e.preventDefault();
              onTapHidKey(chord.usage, hwMods | chord.extraMod);
              if (stickyModifiers !== 0) onSetModifiers(0);
              resetImeSentinel();
            }
          }
        }}
      />

      {/* Translucent Header Switcher: IME | (Shortcuts) | PC Keyboard | Close */}
      {(() => {
        const isUltraCompactImeHeader =
          effectiveLandscape && tab === "ime" && !showInlineImeShortcuts;
        const compactTabStyle: React.CSSProperties | undefined = isUltraCompactImeHeader
          ? { height: 28, fontSize: 12.5 }
          : undefined;
        return (
          <div
            className="kr-kuku-kbd-header"
            style={
              isUltraCompactImeHeader
                ? {
                    height: 28,
                    minHeight: 28,
                    borderBottom: imeActive ? "none" : undefined,
                  }
                : undefined
            }
          >
            <div
              className="kr-kuku-kbd-tabs"
              style={!showInlineImeShortcuts ? { gap: 20 } : undefined}
            >
              <button
                type="button"
                className={`kr-kuku-kbd-tab ${tab === "ime" ? "active" : ""}`}
                style={compactTabStyle}
                onPointerDown={(e) => {
                  if (tab === "ime") e.preventDefault();
                }}
                onClick={() => {
                  setTab("ime");
                  focusHiddenIme();
                }}
              >
                {t("kuku.imeTab")}
              </button>
              {!showInlineImeShortcuts && (
                <button
                  type="button"
                  className={`kr-kuku-kbd-tab ${tab === "shortcuts" ? "active" : ""}`}
                  style={compactTabStyle}
                  onClick={() => {
                    stopKeyRepeat();
                    setTab("shortcuts");
                    imeRef.current?.blur();
                  }}
                >
                  {t("kuku.shortcutsTab")}
                </button>
              )}
              <button
                type="button"
                className={`kr-kuku-kbd-tab ${tab === "pc" ? "active" : ""}`}
                style={compactTabStyle}
                onClick={() => {
                  stopKeyRepeat();
                  setTab("pc");
                  imeRef.current?.blur();
                }}
              >
                {t("kuku.pcKbdTab")}
              </button>
            </div>
            <button
              type="button"
              aria-label="Close Keyboard"
              className="kr-kuku-kbd-close"
              style={isUltraCompactImeHeader ? { width: 22, height: 22, fontSize: 11 } : undefined}
              onClick={() => {
                stopKeyRepeat();
                releaseAllHeldModifiers();
                imeRef.current?.blur();
                onClose();
              }}
            >
              ✕
            </button>
          </div>
        );
      })()}

      {/* Mode 1: Zero-Overflow Non-Blurring Quick Desktop Rail + Fn Drawer above System Soft Keyboard */}
      {tab === "ime" && (
        <>
          {showInlineImeShortcuts && (
            <>
              {imeFnExpanded && (
                <div
                  role="group"
                  aria-label="Function Keys F1 to F12"
                  style={{
                    display: "grid",
                    gridTemplateColumns: isWideTabletDeck
                      ? "repeat(15, minmax(0, 1fr))"
                      : "repeat(5, minmax(0, 1fr))",
                    gap: 4,
                    padding: "5px 6px 2px",
                  }}
                  onPointerDown={(e) => e.stopPropagation()}
                >
                  {FUNCTION_KEYS_F1_F12.map((fnKey) => (
                    <button
                      key={fnKey.usage}
                      type="button"
                      style={quickBarBtnBaseStyle}
                      {...bindRepeatablePointerHandlers(fnKey)}
                    >
                      {fnKey.main}
                    </button>
                  ))}
                  <button
                    type="button"
                    style={quickBarBtnBaseStyle}
                    {...bindRepeatablePointerHandlers({ main: "Del", usage: 0x4c, repeatable: true })}
                  >
                    Del
                  </button>
                  <button
                    type="button"
                    style={quickBarBtnBaseStyle}
                    {...bindRepeatablePointerHandlers({ main: "Home", usage: 0x4a })}
                  >
                    Home
                  </button>
                  <button
                    type="button"
                    style={quickBarBtnBaseStyle}
                    {...bindRepeatablePointerHandlers({ main: "End", usage: 0x4d })}
                  >
                    End
                  </button>
                </div>
              )}

              <div
                role="toolbar"
                aria-label="Desktop Quick Keys"
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(11, minmax(0, 1fr))",
                  gap: 4,
                  padding: "5px 6px",
                }}
                onPointerDown={(e) => {
                  // Keep hidden `<textarea>` focused so tapping quick keys never collapses iOS soft keyboard!
                  e.stopPropagation();
                }}
              >
                <button
                  type="button"
                  style={quickBarBtnBaseStyle}
                  {...bindRepeatablePointerHandlers({ main: "Esc", usage: 0x29 })}
                >
                  Esc
                </button>
                <button
                  type="button"
                  style={quickBarBtnBaseStyle}
                  {...bindRepeatablePointerHandlers({ main: "Tab", usage: 0x2b, repeatable: true })}
                >
                  Tab
                </button>

                {[
                  { bit: MOD_BIT_CTRL, label: "Ctrl" },
                  { bit: MOD_BIT_ALT, label: isMacTarget ? "Opt" : "Alt" },
                  { bit: MOD_BIT_META, label: isMacTarget ? "⌘" : "Win" },
                  { bit: MOD_BIT_SHIFT, label: "Shift" },
                ].map((mod) => {
                  const active = (activeVisualModMask & mod.bit) !== 0;
                  return (
                    <button
                      key={mod.bit}
                      type="button"
                      aria-pressed={active}
                      style={active ? quickBarModActiveStyle : quickBarBtnBaseStyle}
                      onPointerDown={(e) => {
                        e.stopPropagation();
                        e.preventDefault();
                        toggleImeQuickModifier(mod.bit);
                      }}
                    >
                      {mod.label}
                    </button>
                  );
                })}

                {ARROW_KEYS_CLUSTER.map((arrow) => (
                  <button
                    key={arrow.usage}
                    type="button"
                    style={quickBarBtnBaseStyle}
                    {...bindRepeatablePointerHandlers(arrow)}
                  >
                    {arrow.main}
                  </button>
                ))}

                <button
                  type="button"
                  aria-expanded={imeFnExpanded}
                  style={imeFnExpanded ? quickBarModActiveStyle : quickBarBtnBaseStyle}
                  onPointerDown={(e) => {
                    e.stopPropagation();
                    e.preventDefault();
                    triggerHapticSafe("light");
                    setImeFnExpanded((prev) => !prev);
                  }}
                >
                  Fn
                </button>
              </div>
            </>
          )}

          {!imeActive && (
            <button
              type="button"
              className="kr-kuku-ime-reopen"
              onClick={focusHiddenIme}
            >
              {t("kuku.imeReopenHint")}
            </button>
          )}
        </>
      )}

      {/* Mode 1B: Dedicated Compact Shortcuts Panel when Inline IME Shortcut Bar is Hidden */}
      {tab === "shortcuts" && !showInlineImeShortcuts && (() => {
        const primaryModBit = isMacTarget ? MOD_BIT_META : MOD_BIT_CTRL;
        const primaryPrefix = isMacTarget ? "⌘+" : "Ctrl+";
        const scBtnStyle: React.CSSProperties = {
          ...quickBarBtnBaseStyle,
          height: effectiveLandscape ? 28 : 32,
          fontSize: effectiveLandscape ? 11.5 : 11,
        };
        const scModActiveStyle: React.CSSProperties = {
          ...quickBarModActiveStyle,
          height: effectiveLandscape ? 28 : 32,
          fontSize: effectiveLandscape ? 11.5 : 11,
        };
        const commonCombos: Array<{ label: string; usage: number; modBit: number }> = [
          { label: `${primaryPrefix}C`, usage: 0x06, modBit: primaryModBit },
          { label: `${primaryPrefix}V`, usage: 0x19, modBit: primaryModBit },
          { label: `${primaryPrefix}X`, usage: 0x1b, modBit: primaryModBit },
          { label: `${primaryPrefix}Z`, usage: 0x1d, modBit: primaryModBit },
          { label: `${primaryPrefix}A`, usage: 0x04, modBit: primaryModBit },
          { label: `${primaryPrefix}S`, usage: 0x16, modBit: primaryModBit },
          { label: "Alt+Tab", usage: 0x2b, modBit: MOD_BIT_ALT },
        ];
        const navKeys: PcKeyDef[] = [
          { main: "Home", usage: 0x4a },
          { main: "End", usage: 0x4d },
          { main: "PgUp", usage: 0x4b, repeatable: true },
          { main: "PgDn", usage: 0x4e, repeatable: true },
          ...ARROW_KEYS_CLUSTER,
        ];
        return (
          <div
            role="region"
            aria-label={t("kuku.shortcutsTab")}
            style={{
              display: "flex",
              flexDirection: "column",
              gap: effectiveLandscape ? 4 : 6,
              padding: effectiveLandscape ? "5px 8px 6px" : "8px 8px 10px",
            }}
          >
            {/* Row 1: Modifiers (Ctrl, Alt/Opt, Win/Cmd, Shift) + Esc, Tab, Del, Backspace */}
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(8, minmax(0, 1fr))",
                gap: 4,
              }}
            >
              {[
                { bit: MOD_BIT_CTRL, label: "Ctrl" },
                { bit: MOD_BIT_ALT, label: isMacTarget ? "Opt" : "Alt" },
                { bit: MOD_BIT_META, label: isMacTarget ? "⌘" : "Win" },
                { bit: MOD_BIT_SHIFT, label: "Shift" },
              ].map((mod) => {
                const active = (activeVisualModMask & mod.bit) !== 0;
                return (
                  <button
                    key={mod.bit}
                    type="button"
                    aria-pressed={active}
                    style={active ? scModActiveStyle : scBtnStyle}
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      e.preventDefault();
                      toggleImeQuickModifier(mod.bit);
                    }}
                  >
                    {mod.label}
                  </button>
                );
              })}
              {[
                { main: "Esc", usage: 0x29 },
                { main: "Tab", usage: 0x2b, repeatable: true },
                { main: "Del", usage: 0x4c, repeatable: true },
                { main: "⌫", usage: 0x2a, repeatable: true },
              ].map((key) => (
                <button
                  key={key.usage}
                  type="button"
                  style={scBtnStyle}
                  {...bindRepeatablePointerHandlers(key)}
                >
                  {key.main}
                </button>
              ))}
            </div>

            {/* Row 2: Common One-Tap Chords + Enter */}
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(8, minmax(0, 1fr))",
                gap: 4,
              }}
            >
              {commonCombos.map((combo) => (
                <button
                  key={combo.label}
                  type="button"
                  style={scBtnStyle}
                  onPointerDown={(e) => {
                    e.stopPropagation();
                    e.preventDefault();
                    stopKeyRepeat();
                    triggerHapticSafe("light");
                    onTapHidKey(combo.usage, combo.modBit);
                  }}
                >
                  {combo.label}
                </button>
              ))}
              <button
                type="button"
                style={scBtnStyle}
                {...bindRepeatablePointerHandlers({ main: "Enter", usage: 0x28 })}
              >
                Enter
              </button>
            </div>

            {/* Row 3: Navigation Strip (Home, End, PgUp, PgDn, Arrows) */}
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(8, minmax(0, 1fr))",
                gap: 4,
              }}
            >
              {navKeys.map((nav) => (
                <button
                  key={nav.usage}
                  type="button"
                  style={scBtnStyle}
                  {...bindRepeatablePointerHandlers(nav)}
                >
                  {nav.main}
                </button>
              ))}
            </div>

            {/* Compact Function Row (F1..F12) */}
            <div
              style={{
                display: "grid",
                gridTemplateColumns:
                  effectiveLandscape || isWideTabletDeck
                    ? "repeat(12, minmax(0, 1fr))"
                    : "repeat(6, minmax(0, 1fr))",
                gap: 4,
              }}
            >
              {FUNCTION_KEYS_F1_F12.map((fnKey) => (
                <button
                  key={fnKey.usage}
                  type="button"
                  style={{
                    ...scBtnStyle,
                    height: effectiveLandscape ? 26 : 28,
                    fontSize: 11,
                  }}
                  {...bindRepeatablePointerHandlers(fnKey)}
                >
                  {fnKey.main}
                </button>
              ))}
            </div>
          </div>
        );
      })()}

      {/* Mode 2: Translucent Desktop PC Keyboard (Full Single-View on iPad >= 700px, 2-Page Swipable on Phone) */}
      {tab === "pc" && (
        <div
          className="kr-kuku-pc-deck"
          onTouchStart={(e) => {
            swipeStartXRef.current = e.touches[0]?.clientX ?? null;
            swipeStartYRef.current = e.touches[0]?.clientY ?? null;
          }}
          onTouchEnd={(e) => {
            const sx = swipeStartXRef.current;
            const sy = swipeStartYRef.current;
            swipeStartXRef.current = null;
            swipeStartYRef.current = null;
            if (sx === null || sy === null) return;
            const endX = e.changedTouches[0]?.clientX ?? sx;
            const endY = e.changedTouches[0]?.clientY ?? sy;
            const dx = endX - sx;
            const dy = endY - sy;
            if (Math.abs(dx) <= Math.abs(dy) * 1.2) return;
            if (dx < -38 && pcPage === 0) {
              stopKeyRepeat();
              setPcPage(1);
            } else if (dx > 38 && pcPage === 1) {
              stopKeyRepeat();
              setPcPage(0);
            }
          }}
        >
          {/* Top Modifier Bar: Combo Mode + Esc/Tab (on wide) + Control / Shift / Option / Cmd */}
          <div className="kr-kuku-mod-row">
            <button
              type="button"
              className={`kr-kuku-combo-toggle ${comboMode ? "checked" : ""}`}
              onClick={() => {
                const next = !comboMode;
                setComboMode(next);
                if (!next && stickyModifiers !== heldModMaskRef.current) {
                  onSetModifiers(heldModMaskRef.current);
                }
              }}
            >
              <span className="kr-kuku-checkbox">{comboMode ? "✓" : ""}</span>
              <span>{t("kuku.comboMode")}</span>
            </button>

            {isWideTabletDeck && (
              <>
                <button
                  type="button"
                  className="kr-kuku-mod-btn"
                  style={{ flex: "0 0 52px" }}
                  {...bindRepeatablePointerHandlers({ main: "Esc", usage: 0x29 })}
                >
                  Esc
                </button>
                <button
                  type="button"
                  className="kr-kuku-mod-btn"
                  style={{ flex: "0 0 52px" }}
                  {...bindRepeatablePointerHandlers({ main: "Tab", usage: 0x2b, repeatable: true })}
                >
                  Tab
                </button>
              </>
            )}

            {[
              { bit: MOD_BIT_CTRL, usage: 0xe0, label: "Control" },
              { bit: MOD_BIT_SHIFT, usage: 0xe1, label: "Shift" },
              { bit: MOD_BIT_ALT, usage: 0xe2, label: isMacTarget ? "Option" : "Alt" },
              { bit: MOD_BIT_META, usage: 0xe3, label: isMacTarget ? "⌘" : "Win" },
            ].map((mod) => {
              const isActive = (activeVisualModMask & mod.bit) !== 0;
              return (
                <button
                  key={mod.bit}
                  type="button"
                  aria-pressed={isActive}
                  className={`kr-kuku-mod-btn ${isActive ? "active" : ""}`}
                  onPointerDown={(e) => handlePcModifierPointerDown(e, mod.bit, mod.usage)}
                  onPointerUp={(e) => handlePcModifierPointerUp(e, mod.bit, mod.usage)}
                  onPointerCancel={() => handlePcModifierPointerCancel(mod.bit, mod.usage)}
                  onLostPointerCapture={() => handlePcModifierPointerCancel(mod.bit, mod.usage)}
                >
                  {mod.label}
                </button>
              );
            })}
          </div>

          {/* Wide iPadOS Pro Dedicated Function Row (`F1..F12` + `Del`) */}
          {isWideTabletDeck && pcPage === 0 && (
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "repeat(13, minmax(0, 1fr))",
                gap: 4,
              }}
            >
              {FUNCTION_KEYS_F1_F12.map((fnKey) =>
                renderPcKey(fnKey, { height: 32 })
              )}
              {renderPcKey({ main: "Del", usage: 0x4c, repeatable: true }, { height: 32 })}
            </div>
          )}

          {pcPage === 0 ? (
            <div className="kr-kuku-pc-page">
              <div className="kr-kuku-row-10">{PAGE1_ROW1.map((k) => renderPcKey(k))}</div>
              <div className="kr-kuku-row-10">{PAGE1_ROW2.map((k) => renderPcKey(k))}</div>
              <div className="kr-kuku-row-10">{PAGE1_ROW3.map((k) => renderPcKey(k))}</div>
              <div className="kr-kuku-row-10">{PAGE1_ROW4.map((k) => renderPcKey(k))}</div>
              <div className="kr-kuku-row-bottom">
                {PAGE1_ROW5.map((k) =>
                  renderPcKey(
                    k,
                    k.span ? { flex: `${k.span * 0.78} 1 0` } : { flex: "1 1 0" }
                  )
                )}
                {isWideTabletDeck &&
                  ARROW_KEYS_CLUSTER.map((arrow) =>
                    renderPcKey(arrow, { flex: "0.85 1 0" })
                  )}
              </div>
            </div>
          ) : (
            <div className="kr-kuku-pc-page">
              {PAGE2_ROWS.map((row, rIdx) => (
                <div key={rIdx} className="kr-kuku-row-6">
                  {row.map((cell, cIdx) =>
                    cell ? (
                      renderPcKey(cell)
                    ) : (
                      <div key={`empty-${rIdx}-${cIdx}`} style={{ visibility: "hidden" }} />
                    )
                  )}
                </div>
              ))}
            </div>
          )}

          {/* 2-Page Pill Indicator */}
          <div className="kr-kuku-page-dots">
            <button
              type="button"
              aria-label="Keyboard Page 1"
              className={`kr-kuku-page-dot ${pcPage === 0 ? "active" : ""}`}
              onClick={() => {
                stopKeyRepeat();
                setPcPage(0);
              }}
            />
            <button
              type="button"
              aria-label="Keyboard Page 2"
              className={`kr-kuku-page-dot ${pcPage === 1 ? "active" : ""}`}
              onClick={() => {
                stopKeyRepeat();
                setPcPage(1);
              }}
            />
          </div>
        </div>
      )}
    </div>
  );
}
