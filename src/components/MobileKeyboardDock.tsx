import { useEffect, useRef, useState } from "react";
import { triggerHapticSafe } from "../api/remote";

interface MobileKeyboardDockProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  open: boolean;
  isMacTarget: boolean;
  cssRotated90?: boolean;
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
  { main: "Space", usage: 0x2c, span: 2 },
  { main: "Enter", usage: 0x28, span: 2 },
];

const PAGE2_ROWS: Array<Array<PcKeyDef | null>> = [
  [
    { main: "Esc", usage: 0x29 },
    { main: "Tab", usage: 0x2b },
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
    { main: "PgUp", usage: 0x4b },
  ],
  [
    { main: "F4", usage: 0x3d },
    { main: "F5", usage: 0x3e },
    { main: "F6", usage: 0x3f },
    { main: "Del", usage: 0x4c, repeatable: true },
    { main: "End", usage: 0x4d },
    { main: "PgDn", usage: 0x4e },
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

export function MobileKeyboardDock(props: MobileKeyboardDockProps) {
  const {
    t,
    open,
    isMacTarget,
    cssRotated90 = false,
    keyboardInsetPx,
    softKeyboardVisible = false,
    stickyModifiers,
    onSetModifiers,
    onTapHidKey,
    onDirectText,
    onObstaclePxChange,
    onClose,
  } = props;

  const [tab, setTab] = useState<"ime" | "pc">("ime");
  const [pcPage, setPcPage] = useState<0 | 1>(0);
  const [comboMode, setComboMode] = useState(false);

  const dockRootRef = useRef<HTMLDivElement | null>(null);
  const imeRef = useRef<HTMLTextAreaElement | null>(null);
  const composingRef = useRef(false);
  const swipeStartXRef = useRef<number | null>(null);
  const repeatTimerRef = useRef<number>(0);
  const repeatIntervalRef = useRef<number>(0);

  const stopKeyRepeat = () => {
    if (repeatTimerRef.current) {
      window.clearTimeout(repeatTimerRef.current);
      repeatTimerRef.current = 0;
    }
    if (repeatIntervalRef.current) {
      window.clearInterval(repeatIntervalRef.current);
      repeatIntervalRef.current = 0;
    }
  };

  useEffect(() => {
    return () => stopKeyRepeat();
  }, []);

  const focusHiddenIme = () => {
    const el = imeRef.current;
    if (!el) return;
    el.value = IME_SENTINEL;
    el.focus({ preventScroll: true });
    try {
      el.setSelectionRange(IME_SENTINEL.length, IME_SENTINEL.length);
    } catch {
      // ignore on older WebViews
    }
  };

  useEffect(() => {
    if (!open) {
      stopKeyRepeat();
      setComboMode(false);
      if (stickyModifiers !== 0) {
        onSetModifiers(0);
      }
      onObstaclePxChange?.(0);
      imeRef.current?.blur();
      return;
    }
    if (tab === "ime") {
      const id = window.setTimeout(focusHiddenIme, 35);
      return () => window.clearTimeout(id);
    } else {
      imeRef.current?.blur();
    }
  }, [open, tab]);

  useEffect(() => {
    if (!onObstaclePxChange) return;
    if (!open) {
      onObstaclePxChange(0);
      return;
    }
    const syncObstacle = () => {
      const dockEl = dockRootRef.current;
      const rect = dockEl ? dockEl.getBoundingClientRect() : null;
      const dockH = rect ? Math.round(cssRotated90 ? rect.width : rect.height) : 42;
      const imePx = tab === "ime" ? Math.max(0, keyboardInsetPx) : 0;
      onObstaclePxChange(imePx + dockH);
    };
    syncObstacle();
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined" && dockRootRef.current) {
      ro = new ResizeObserver(syncObstacle);
      ro.observe(dockRootRef.current);
    }
    return () => {
      ro?.disconnect();
    };
  }, [open, tab, keyboardInsetPx, pcPage, cssRotated90, onObstaclePxChange]);

  if (!open) return null;

  const resetImeSentinel = () => {
    const el = imeRef.current;
    if (!el) return;
    el.value = IME_SENTINEL;
    try {
      el.setSelectionRange(IME_SENTINEL.length, IME_SENTINEL.length);
    } catch {
      // ignore
    }
  };

  const triggerPcKey = (usage: number) => {
    triggerHapticSafe("light");
    const activeMods = comboMode ? stickyModifiers : 0;
    onTapHidKey(usage, activeMods);
    // Single-use Combo Mode: automatically exit comboMode & clear modifiers right after 1 chord
    // so subsequent normal keypresses NEVER misfire accidental shortcuts (`Ctrl+W` / `Cmd+Q`).
    if (comboMode || stickyModifiers !== 0) {
      onSetModifiers(0);
      setComboMode(false);
    }
  };

  const handleModifierClick = (bit: number, standaloneHidUsage: number) => {
    triggerHapticSafe("medium");
    if (!comboMode) {
      // When Combo Mode is NOT checked, tapping a modifier sends its standalone key tap
      // (e.g. Win/Cmd opens Start Menu, Shift switches IME) without sticky-latching!
      onTapHidKey(standaloneHidUsage, 0);
      return;
    }
    const next = stickyModifiers ^ bit;
    onSetModifiers(next);
  };

  const renderPcKey = (key: PcKeyDef, extraStyle?: React.CSSProperties) => (
    <button
      key={`${key.main}-${key.usage}`}
      type="button"
      className="kr-kuku-pckey"
      style={extraStyle}
      onPointerDown={(e) => {
        e.stopPropagation();
        e.preventDefault();
        stopKeyRepeat();
        triggerPcKey(key.usage);
        if (key.repeatable) {
          repeatTimerRef.current = window.setTimeout(() => {
            repeatIntervalRef.current = window.setInterval(() => {
              // One-shot sticky modifiers were already consumed on initial press (`triggerPcKey`),
              // so repeats emit pure unmodified Backspace/Arrow/Tab strokes!
              onTapHidKey(key.usage, 0);
            }, 65);
          }, 340);
        }
      }}
      onPointerUp={(e) => {
        e.stopPropagation();
        stopKeyRepeat();
      }}
      onPointerCancel={stopKeyRepeat}
      onPointerLeave={stopKeyRepeat}
    >
      {key.top && <span className="kr-kuku-pckey-top">{key.top}</span>}
      <span className="kr-kuku-pckey-main">{key.main}</span>
    </button>
  );

  const imeActive = Boolean(softKeyboardVisible || keyboardInsetPx > 0);

  return (
    <div
      ref={dockRootRef}
      className="kr-kuku-kbd-dock kr-kuku-floating-ctl"
      style={{
        bottom:
          tab === "ime" && keyboardInsetPx > 0 && !cssRotated90
            ? `${keyboardInsetPx}px`
            : 0,
        right:
          tab === "ime" && keyboardInsetPx > 0 && cssRotated90
            ? `${keyboardInsetPx}px`
            : 0,
        paddingBottom:
          tab === "ime" && imeActive
            ? 0
            : "max(var(--kuku-safe-bottom, 0px), env(safe-area-inset-bottom, 0px))",
      }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      {/* Hidden Direct-Streaming OS IME Capture Surface (Zero Visible Text Box!) */}
      <textarea
        ref={imeRef}
        aria-label="Direct IME Input"
        inputMode="text"
        enterKeyHint="send"
        autoCapitalize="none"
        autoCorrect="off"
        autoComplete="off"
        spellCheck={false}
        defaultValue={IME_SENTINEL}
        style={{
          position: "fixed",
          left: 16,
          top: "35%",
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
        }}
        onCompositionEnd={(e) => {
          composingRef.current = false;
          const committed = e.data || e.currentTarget.value.replace(/\u200B/g, "");
          if (committed) {
            onDirectText(committed);
          }
          resetImeSentinel();
        }}
        onChange={(e) => {
          if (composingRef.current) return;
          const raw = e.currentTarget.value;
          if (raw.length < IME_SENTINEL.length && !raw.replace(/\u200B/g, "")) {
            const deletedCount = Math.max(1, IME_SENTINEL.length - raw.length);
            for (let i = 0; i < deletedCount; i++) {
              onTapHidKey(0x2a, 0);
            }
            resetImeSentinel();
            return;
          }
          const clean = raw.replace(/\u200B/g, "");
          if (!clean) {
            resetImeSentinel();
            return;
          }
          if (clean === "\n" || clean === "\r\n") {
            onTapHidKey(0x28, 0);
          } else {
            onDirectText(clean);
          }
          resetImeSentinel();
        }}
        onKeyDown={(e) => {
          if (composingRef.current) return;
          if (e.key === "Backspace") {
            const clean = e.currentTarget.value.replace(/\u200B/g, "");
            if (!clean) {
              e.preventDefault();
              onTapHidKey(0x2a, 0);
              resetImeSentinel();
            }
          } else if (e.key === "Enter") {
            e.preventDefault();
            const clean = e.currentTarget.value.replace(/\u200B/g, "");
            if (clean) onDirectText(clean);
            onTapHidKey(0x28, 0);
            resetImeSentinel();
          } else if (e.key === "Tab") {
            e.preventDefault();
            onTapHidKey(0x2b, 0);
          } else if (e.key === "Escape") {
            e.preventDefault();
            onTapHidKey(0x29, 0);
          }
        }}
      />

      {/* Translucent Header Switcher: IME | PC Keyboard | Close */}
      <div className="kr-kuku-kbd-header">
        <div className="kr-kuku-kbd-tabs">
          <button
            type="button"
            className={`kr-kuku-kbd-tab ${tab === "ime" ? "active" : ""}`}
            onClick={() => {
              setTab("ime");
              focusHiddenIme();
            }}
          >
            {t("kuku.imeTab")}
          </button>
          <button
            type="button"
            className={`kr-kuku-kbd-tab ${tab === "pc" ? "active" : ""}`}
            onClick={() => {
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
          onClick={() => {
            imeRef.current?.blur();
            onClose();
          }}
        >
          ✕
        </button>
      </div>

      {/* Mode 1: Direct IME Hint Strip when OS Soft Keyboard is Collapsed */}
      {tab === "ime" && !imeActive && (
        <button
          type="button"
          className="kr-kuku-ime-reopen"
          onClick={focusHiddenIme}
        >
          {t("kuku.imeReopenHint")}
        </button>
      )}

      {/* Mode 2: 2-Page Swipable Translucent PC Keyboard */}
      {tab === "pc" && (
        <div
          className="kr-kuku-pc-deck"
          onTouchStart={(e) => {
            swipeStartXRef.current = e.touches[0]?.clientX ?? null;
          }}
          onTouchEnd={(e) => {
            const sx = swipeStartXRef.current;
            swipeStartXRef.current = null;
            if (sx === null) return;
            const endX = e.changedTouches[0]?.clientX ?? sx;
            const dx = endX - sx;
            if (dx < -38 && pcPage === 0) {
              setPcPage(1);
            } else if (dx > 38 && pcPage === 1) {
              setPcPage(0);
            }
          }}
        >
          {/* Top Modifier Bar: Combo Mode + Control / Shift / Option / Cmd */}
          <div className="kr-kuku-mod-row">
            <button
              type="button"
              className={`kr-kuku-combo-toggle ${comboMode ? "checked" : ""}`}
              onClick={() => {
                const next = !comboMode;
                setComboMode(next);
                if (!next && stickyModifiers !== 0) {
                  onSetModifiers(0);
                }
              }}
            >
              <span className="kr-kuku-checkbox">{comboMode ? "✓" : ""}</span>
              <span>{t("kuku.comboMode")}</span>
            </button>

            {[
              { bit: 0x01, usage: 0xe0, label: "Control" },
              { bit: 0x02, usage: 0xe1, label: "Shift" },
              { bit: 0x04, usage: 0xe2, label: isMacTarget ? "Option" : "Alt" },
              { bit: 0x08, usage: 0xe3, label: isMacTarget ? "⌘" : "Win" },
            ].map((mod) => (
              <button
                key={mod.bit}
                type="button"
                className={`kr-kuku-mod-btn ${comboMode && (stickyModifiers & mod.bit) !== 0 ? "active" : ""}`}
                onClick={() => handleModifierClick(mod.bit, mod.usage)}
              >
                {mod.label}
              </button>
            ))}
          </div>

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
              onClick={() => setPcPage(0)}
            />
            <button
              type="button"
              aria-label="Keyboard Page 2"
              className={`kr-kuku-page-dot ${pcPage === 1 ? "active" : ""}`}
              onClick={() => setPcPage(1)}
            />
          </div>
        </div>
      )}
    </div>
  );
}
