import { useEffect, useRef, useState } from "react";
import {
  BUILTIN_THEME_PRESETS,
  normalizeHexColor,
  type DesktopHomeLayoutMode,
  type ThemeAppearanceMode,
  type ThemeButtonStyle,
  type ThemePreferencesV2,
  type ThemePresetId,
} from "./themeEngine";

export interface ThemePaletteControlsProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  prefs: ThemePreferencesV2;
  onChangePrefs: (next: ThemePreferencesV2) => void;
  showLayoutSwitch?: boolean;
  compact?: boolean;
}

export function ThemePaletteControls({
  t,
  prefs,
  onChangePrefs,
  showLayoutSwitch = true,
  compact = false,
}: ThemePaletteControlsProps) {
  const [hexDraft, setHexDraft] = useState(prefs.customAccentHex);

  useEffect(() => {
    setHexDraft(prefs.customAccentHex);
  }, [prefs.customAccentHex]);

  const setMode = (mode: ThemeAppearanceMode) => {
    onChangePrefs({ ...prefs, mode, updatedAtMs: Date.now() });
  };

  const setPreset = (presetId: ThemePresetId) => {
    onChangePrefs({ ...prefs, presetId, updatedAtMs: Date.now() });
  };

  const setCustomColor = (hex: string) => {
    const normalized = normalizeHexColor(hex, prefs.customAccentHex);
    setHexDraft(normalized);
    onChangePrefs({
      ...prefs,
      presetId: "custom",
      customAccentHex: normalized,
      updatedAtMs: Date.now(),
    });
  };

  const setButtonStyle = (buttonStyle: ThemeButtonStyle) => {
    onChangePrefs({ ...prefs, buttonStyle, updatedAtMs: Date.now() });
  };

  const setHomeLayout = (homeLayout: DesktopHomeLayoutMode) => {
    onChangePrefs({ ...prefs, homeLayout, updatedAtMs: Date.now() });
  };

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: compact ? 12 : 14 }}>
      {/* 1. Light / Dark / System Mode */}
      <div>
        <div
          style={{
            fontSize: 11.5,
            fontWeight: 600,
            color: "var(--text-secondary)",
            marginBottom: 6,
          }}
        >
          {t("theme.appearanceModeLabel")}
        </div>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(3, 1fr)",
            gap: 6,
            background: "var(--bg-subbox)",
            padding: 3,
            borderRadius: 8,
            border: "1px solid var(--border-subtle)",
          }}
        >
          {(["light", "dark", "system"] as const).map((m) => {
            const active = prefs.mode === m;
            return (
              <button
                key={m}
                type="button"
                onClick={() => setMode(m)}
                style={{
                  height: 28,
                  borderRadius: 6,
                  border: active ? "1px solid var(--border-subtle)" : "1px solid transparent",
                  background: active ? "var(--bg-surface)" : "transparent",
                  color: active ? "var(--text-strong)" : "var(--text-secondary)",
                  fontSize: 12,
                  fontWeight: active ? 600 : 500,
                  cursor: "pointer",
                  boxShadow: active ? "var(--shadow-sm)" : "none",
                }}
              >
                {m === "light"
                  ? t("theme.modeLight")
                  : m === "dark"
                  ? t("theme.modeDark")
                  : t("theme.modeSystem")}
              </button>
            );
          })}
        </div>
      </div>

      {/* 2. Built-in Curated Palettes */}
      <div>
        <div
          style={{
            fontSize: 11.5,
            fontWeight: 600,
            color: "var(--text-secondary)",
            marginBottom: 7,
          }}
        >
          {t("theme.presetPaletteLabel")}
        </div>
        <div
          style={{
            display: "grid",
            gridTemplateColumns: compact ? "repeat(2, minmax(0, 1fr))" : "repeat(3, minmax(0, 1fr))",
            gap: 6,
          }}
        >
          {BUILTIN_THEME_PRESETS.map((p) => {
            const selected = prefs.presetId === p.id;
            return (
              <button
                key={p.id}
                type="button"
                onClick={() => setPreset(p.id)}
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  height: 32,
                  padding: "0 9px",
                  borderRadius: 7,
                  border: selected
                    ? "1.5px solid var(--accent)"
                    : "1px solid var(--border-subtle)",
                  background: selected ? "var(--accent-soft)" : "var(--bg-surface)",
                  color: selected ? "var(--text-strong)" : "var(--text-primary)",
                  fontSize: 12,
                  fontWeight: selected ? 600 : 500,
                  cursor: "pointer",
                  textAlign: "left",
                  minWidth: 0,
                }}
              >
                <span
                  aria-hidden="true"
                  style={{
                    width: 14,
                    height: 14,
                    borderRadius: 999,
                    background: p.isLegacy
                      ? "linear-gradient(135deg, #a855f7, #6366f1, #06b6d4)"
                      : p.swatchHex,
                    border: "1px solid rgba(128,128,128,0.28)",
                    flexShrink: 0,
                  }}
                />
                <span
                  style={{
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {t(p.labelKey)}
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* 3. Free Custom Hex Color Picker */}
      <div>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            marginBottom: 6,
          }}
        >
          <span style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
            {t("theme.customColorLabel")}
          </span>
          {prefs.presetId === "custom" && (
            <span
              style={{
                fontSize: 10.5,
                fontWeight: 600,
                color: "var(--accent-text)",
                background: "var(--accent-soft)",
                padding: "1px 7px",
                borderRadius: 999,
              }}
            >
              {t("theme.customActiveTag")}
            </span>
          )}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <label
            style={{
              position: "relative",
              width: 34,
              height: 32,
              borderRadius: 7,
              border:
                prefs.presetId === "custom"
                  ? "2px solid var(--accent)"
                  : "1px solid var(--border-strong)",
              background: prefs.customAccentHex,
              cursor: "pointer",
              flexShrink: 0,
              overflow: "hidden",
            }}
            title={t("theme.pickCustomColorTitle")}
          >
            <input
              type="color"
              value={normalizeHexColor(prefs.customAccentHex)}
              onChange={(e) => setCustomColor(e.target.value)}
              style={{
                position: "absolute",
                inset: -4,
                width: 44,
                height: 44,
                opacity: 0,
                cursor: "pointer",
              }}
            />
          </label>
          <input
            className="kr-input"
            value={hexDraft}
            maxLength={7}
            placeholder="#2563eb"
            style={{ height: 32, fontSize: 12.5, fontFamily: "ui-monospace, SFMono-Regular, monospace" }}
            onChange={(e) => {
              const v = e.target.value;
              setHexDraft(v);
              if (/^#?[0-9a-fA-F]{6}$/.test(v.trim())) {
                setCustomColor(v);
              }
            }}
            onBlur={() => {
              if (/^#?[0-9a-fA-F]{3}([0-9a-fA-F]{3})?$/.test(hexDraft.trim())) {
                setCustomColor(hexDraft);
              } else {
                setHexDraft(prefs.customAccentHex);
              }
            }}
          />
          <button
            type="button"
            className="kr-btn"
            style={{ height: 32, fontSize: 12, padding: "0 10px" }}
            onClick={() => setCustomColor(hexDraft)}
          >
            {t("theme.applyCustomBtn")}
          </button>
        </div>
      </div>

      {/* 4. Button Texture (Solid Flat vs Subtle Single-Hue Gradient) */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
        }}
      >
        <span style={{ fontSize: 12, color: "var(--text-secondary)", fontWeight: 500 }}>
          {t("theme.buttonStyleLabel")}
        </span>
        <div style={{ display: "inline-flex", gap: 5 }}>
          {(["solid", "subtle-gradient"] as const).map((bs) => {
            const active = prefs.buttonStyle === bs;
            return (
              <button
                key={bs}
                type="button"
                className={`kr-btn${active ? " active" : ""}`}
                style={{ height: 27, padding: "0 10px", fontSize: 11.5 }}
                onClick={() => setButtonStyle(bs)}
              >
                {bs === "solid" ? t("theme.buttonSolid") : t("theme.buttonSubtleGrad")}
              </button>
            );
          })}
        </div>
      </div>

      {/* 5. Smooth Transition Desktop Layout Switch (Bento Workbench vs Classic) */}
      {showLayoutSwitch && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            paddingTop: 8,
            borderTop: "1px solid var(--border-subtle)",
          }}
        >
          <span style={{ fontSize: 12, color: "var(--text-secondary)", fontWeight: 500 }}>
            {t("theme.homeLayoutLabel")}
          </span>
          <div style={{ display: "inline-flex", gap: 5 }}>
            {(["bento", "classic"] as const).map((ly) => {
              const active = prefs.homeLayout === ly;
              return (
                <button
                  key={ly}
                  type="button"
                  className={`kr-btn${active ? " active" : ""}`}
                  style={{ height: 27, padding: "0 10px", fontSize: 11.5 }}
                  onClick={() => setHomeLayout(ly)}
                >
                  {ly === "bento" ? t("theme.layoutBento") : t("theme.layoutClassic")}
                </button>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}

export function ThemeToolbarPopoverButton({
  t,
  prefs,
  onChangePrefs,
}: {
  t: (key: string, params?: Record<string, string | number>) => string;
  prefs: ThemePreferencesV2;
  onChangePrefs: (next: ThemePreferencesV2) => void;
}) {
  const [open, setOpen] = useState(false);
  const [panelPos, setPanelPos] = useState<{ width: number; right: number }>({
    width: 308,
    right: 0,
  });
  const wrapRef = useRef<HTMLDivElement | null>(null);

  const computePanelPos = () => {
    if (typeof window === "undefined" || !wrapRef.current) return;
    const PANEL_MAX = 308;
    const GUTTER = 12;
    const width = Math.min(PANEL_MAX, Math.max(240, window.innerWidth - GUTTER * 2));
    const rect = wrapRef.current.getBoundingClientRect();
    const overflowLeft = GUTTER - (rect.right - width);
    setPanelPos({
      width,
      right: overflowLeft > 0 ? -overflowLeft : 0,
    });
  };

  useEffect(() => {
    if (!open) return;
    computePanelPos();
    const onPointerDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("resize", computePanelPos);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("resize", computePanelPos);
    };
  }, [open]);

  return (
    <div ref={wrapRef} style={{ position: "relative" }}>
      <button
        type="button"
        className={`kr-pro-tb-icon${open ? " active" : ""}`}
        title={t("theme.popoverTitle")}
        onClick={() => {
          if (!open) computePanelPos();
          setOpen((v) => !v);
        }}
      >
        <svg
          width="16"
          height="16"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.85"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <circle cx="13.5" cy="6.5" r="1" fill="currentColor" />
          <circle cx="17.5" cy="10.5" r="1" fill="currentColor" />
          <circle cx="8.5" cy="7.5" r="1" fill="currentColor" />
          <circle cx="6.5" cy="12.5" r="1" fill="currentColor" />
          <path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.93 0 1.68-.75 1.68-1.68 0-.43-.17-.83-.44-1.13-.27-.29-.43-.68-.43-1.12 0-.93.75-1.68 1.68-1.68H16.5c3.04 0 5.5-2.46 5.5-5.5C22 5.95 17.52 2 12 2z" />
        </svg>
      </button>

      {open && (
        <div
          className="kr-pro-dropdown"
          style={{
            right: panelPos.right,
            top: 42,
            width: panelPos.width,
            padding: "13px 14px",
            zIndex: 60,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              marginBottom: 10,
            }}
          >
            <span style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("theme.popoverTitle")}
            </span>
            <button
              type="button"
              onClick={() =>
                onChangePrefs({
                  ...prefs,
                  presetId: "slate-navy",
                  buttonStyle: "solid",
                  updatedAtMs: Date.now(),
                })
              }
              style={{
                border: "none",
                background: "transparent",
                color: "var(--accent-text)",
                fontSize: 11.5,
                fontWeight: 600,
                cursor: "pointer",
                padding: 0,
              }}
            >
              {t("theme.resetDefaultBtn")}
            </button>
          </div>
          <ThemePaletteControls
            t={t}
            prefs={prefs}
            onChangePrefs={onChangePrefs}
            showLayoutSwitch={true}
            compact={true}
          />
        </div>
      )}
    </div>
  );
}
