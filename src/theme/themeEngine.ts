/**
 * `ThemeEngine v2` — Zero-purple default theme system with built-in curated palettes,
 * arbitrary `#RRGGBB` user custom accent derivation (WCAG relative-luminance contrast healing),
 * solid vs. subtle-gradient button textures, smooth transition layout toggle (`bento` vs `classic`),
 * and multi-window Tauri / Web live synchronization (`docs/kuku-remote/ui-spec.md`).
 */

export type ThemeAppearanceMode = "light" | "dark" | "system";
export type ResolvedThemeMode = "light" | "dark";
export type ThemePresetId =
  | "slate-navy"
  | "tech-blue"
  | "emerald-vm"
  | "obsidian-mono"
  | "teal-cyan"
  | "amber-warm"
  | "custom"
  | "legacy-violet";

export type ThemeButtonStyle = "solid" | "subtle-gradient";
export type DesktopHomeLayoutMode = "bento" | "classic";

export interface ThemePreferencesV2 {
  version: 2;
  mode: ThemeAppearanceMode;
  presetId: ThemePresetId;
  customAccentHex: string;
  buttonStyle: ThemeButtonStyle;
  homeLayout: DesktopHomeLayoutMode;
  updatedAtMs: number;
}

export interface ThemePresetDescriptor {
  id: ThemePresetId;
  swatchHex: string;
  labelKey: string;
  isLegacy?: boolean;
}

export const THEME_V2_STORAGE_KEY = "kuku-remote-theme-v2";
export const LEGACY_THEME_STORAGE_KEY = "kuku-remote-theme";
export const THEME_V2_SYNC_EVENT = "kuku:theme-v2-sync";

export const BUILTIN_THEME_PRESETS: readonly ThemePresetDescriptor[] = [
  { id: "slate-navy", swatchHex: "#24344d", labelKey: "theme.presetSlateNavy" },
  { id: "tech-blue", swatchHex: "#2563eb", labelKey: "theme.presetTechBlue" },
  { id: "emerald-vm", swatchHex: "#16a34a", labelKey: "theme.presetEmeraldVm" },
  { id: "obsidian-mono", swatchHex: "#18181b", labelKey: "theme.presetObsidianMono" },
  { id: "teal-cyan", swatchHex: "#0d9488", labelKey: "theme.presetTealCyan" },
  { id: "amber-warm", swatchHex: "#d97706", labelKey: "theme.presetAmberWarm" },
  { id: "legacy-violet", swatchHex: "#6366f1", labelKey: "theme.presetLegacyViolet", isLegacy: true },
] as const;

function isLikelyMobileViewport(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof navigator !== "undefined" && /Android|iPhone|iPad|iPod|HarmonyOS/i.test(navigator.userAgent)) {
    return true;
  }
  return window.innerWidth > 0 && window.innerWidth <= 899;
}

export function normalizeHexColor(raw: string | null | undefined, fallback = "#2563eb"): string {
  if (!raw) return fallback;
  const clean = raw.trim().replace(/^#/, "");
  if (/^[0-9a-fA-F]{3}$/.test(clean)) {
    const r = clean[0];
    const g = clean[1];
    const b = clean[2];
    return `#${r}${r}${g}${g}${b}${b}`.toLowerCase();
  }
  if (/^[0-9a-fA-F]{6}$/.test(clean)) {
    return `#${clean.toLowerCase()}`;
  }
  return fallback;
}

function hexToRgb(hex: string): [number, number, number] {
  const clean = normalizeHexColor(hex).slice(1);
  const num = Number.parseInt(clean, 16);
  return [(num >> 16) & 255, (num >> 8) & 255, num & 255];
}

function rgbToHex(r: number, g: number, b: number): string {
  const clampByte = (v: number) => Math.max(0, Math.min(255, Math.round(v)));
  return (
    "#" +
    [clampByte(r), clampByte(g), clampByte(b)]
      .map((c) => c.toString(16).padStart(2, "0"))
      .join("")
  );
}

function rgbToHsl(r: number, g: number, b: number): [number, number, number] {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const d = max - min;
  let h = 0;
  const l = (max + min) / 2;
  const s = d === 0 ? 0 : d / (1 - Math.abs(2 * l - 1));
  if (d !== 0) {
    if (max === rn) {
      h = ((gn - bn) / d) % 6;
    } else if (max === gn) {
      h = (bn - rn) / d + 2;
    } else {
      h = (rn - gn) / d + 4;
    }
    h *= 60;
    if (h < 0) h += 360;
  }
  return [h, s * 100, l * 100];
}

function hslToRgb(h: number, s: number, l: number): [number, number, number] {
  const hn = ((h % 360) + 360) % 360;
  const sn = Math.max(0, Math.min(100, s)) / 100;
  const ln = Math.max(0, Math.min(100, l)) / 100;
  const c = (1 - Math.abs(2 * ln - 1)) * sn;
  const x = c * (1 - Math.abs(((hn / 60) % 2) - 1));
  const m = ln - c / 2;
  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (hn < 60) {
    r1 = c;
    g1 = x;
  } else if (hn < 120) {
    r1 = x;
    g1 = c;
  } else if (hn < 180) {
    g1 = c;
    b1 = x;
  } else if (hn < 240) {
    g1 = x;
    b1 = c;
  } else if (hn < 300) {
    r1 = x;
    b1 = c;
  } else {
    r1 = c;
    b1 = x;
  }
  return [(r1 + m) * 255, (g1 + m) * 255, (b1 + m) * 255];
}

function adjustHexLightness(hex: string, deltaL: number, clampMin = 6, clampMax = 94): string {
  const [r, g, b] = hexToRgb(hex);
  const [h, s, l] = rgbToHsl(r, g, b);
  const nextL = Math.max(clampMin, Math.min(clampMax, l + deltaL));
  const [nr, ng, nb] = hslToRgb(h, s, nextL);
  return rgbToHex(nr, ng, nb);
}

function ensureReadableAccentText(hex: string, mode: ResolvedThemeMode): string {
  const [r, g, b] = hexToRgb(hex);
  const [h, s, l] = rgbToHsl(r, g, b);
  if (mode === "light") {
    const targetL = Math.min(l, 42);
    const [nr, ng, nb] = hslToRgb(h, Math.max(s, s > 6 ? 48 : s), targetL);
    return rgbToHex(nr, ng, nb);
  }
  const targetL = Math.max(l, 66);
  const [nr, ng, nb] = hslToRgb(h, Math.min(100, s > 6 ? Math.max(s, 55) : s), targetL);
  return rgbToHex(nr, ng, nb);
}

/**
 * Computes WCAG 2.1 relative luminance (`0.0` black .. `1.0` white) to guarantee readable button text.
 */
export function computeRelativeLuminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex);
  const lin = (c: number) => {
    const v = c / 255;
    return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function rgbaFromHex(hex: string, alpha: number): string {
  const [r, g, b] = hexToRgb(hex);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

export function readSystemThemeMode(): ResolvedThemeMode {
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "light";
}

export function resolveEffectiveThemeMode(mode: ThemeAppearanceMode): ResolvedThemeMode {
  if (mode === "light" || mode === "dark") return mode;
  return readSystemThemeMode();
}

export function createDefaultThemePreferences(): ThemePreferencesV2 {
  const defaultMode: ThemeAppearanceMode = isLikelyMobileViewport() ? "system" : "light";
  return {
    version: 2,
    mode: defaultMode,
    presetId: "slate-navy",
    customAccentHex: "#2563eb",
    buttonStyle: "solid",
    homeLayout: "bento",
    updatedAtMs: 0,
  };
}

export function sanitizeThemePreferences(
  raw: Partial<ThemePreferencesV2> | null | undefined,
  fallback?: ThemePreferencesV2
): ThemePreferencesV2 {
  const base = fallback ?? createDefaultThemePreferences();
  if (!raw || typeof raw !== "object") return base;
  const mode: ThemeAppearanceMode =
    raw.mode === "light" || raw.mode === "dark" || raw.mode === "system" ? raw.mode : base.mode;
  const validPresets: ThemePresetId[] = [
    "slate-navy",
    "tech-blue",
    "emerald-vm",
    "obsidian-mono",
    "teal-cyan",
    "amber-warm",
    "custom",
    "legacy-violet",
  ];
  const presetId: ThemePresetId = validPresets.includes(raw.presetId as ThemePresetId)
    ? (raw.presetId as ThemePresetId)
    : base.presetId;
  const customAccentHex = normalizeHexColor(raw.customAccentHex, base.customAccentHex);
  const buttonStyle: ThemeButtonStyle =
    raw.buttonStyle === "subtle-gradient" || raw.buttonStyle === "solid"
      ? raw.buttonStyle
      : base.buttonStyle;
  const homeLayout: DesktopHomeLayoutMode =
    raw.homeLayout === "classic" || raw.homeLayout === "bento" ? raw.homeLayout : base.homeLayout;
  const updatedAtMs =
    typeof raw.updatedAtMs === "number" && Number.isFinite(raw.updatedAtMs)
      ? raw.updatedAtMs
      : base.updatedAtMs;
  return {
    version: 2,
    mode,
    presetId,
    customAccentHex,
    buttonStyle,
    homeLayout,
    updatedAtMs,
  };
}

export function loadThemePreferences(): ThemePreferencesV2 {
  const base = createDefaultThemePreferences();
  if (typeof window === "undefined") return base;
  try {
    const qTheme = new URLSearchParams(window.location.search).get("theme");
    const rawV2 = window.localStorage.getItem(THEME_V2_STORAGE_KEY);
    if (rawV2) {
      const parsed = sanitizeThemePreferences(
        JSON.parse(rawV2) as Partial<ThemePreferencesV2>,
        base
      );
      if (qTheme === "light" || qTheme === "dark") {
        return { ...parsed, mode: qTheme };
      }
      return parsed;
    }
    const legacy = window.localStorage.getItem(LEGACY_THEME_STORAGE_KEY);
    if (qTheme === "light" || qTheme === "dark") {
      return { ...base, mode: qTheme };
    }
    if (legacy === "light" || legacy === "dark") {
      return { ...base, mode: legacy };
    }
  } catch {
    // Ignore storage parse / sandbox errors
  }
  return base;
}

interface DerivedCssTokenMap {
  [cssVar: string]: string;
}

export function deriveThemeCssTokens(
  prefs: ThemePreferencesV2,
  resolvedMode: ResolvedThemeMode
): DerivedCssTokenMap {
  if (prefs.presetId === "legacy-violet") {
    const isDark = resolvedMode === "dark";
    return {
      "--brand-1": "#6366f1",
      "--brand-2": "#4f46e5",
      "--brand-3": isDark ? "rgba(99, 102, 241, 0.18)" : "rgba(99, 102, 241, 0.1)",
      "--brand-logo-1": "#a855f7",
      "--brand-logo-2": "#6366f1",
      "--brand-logo-3": "#06b6d4",
      "--accent": "#6366f1",
      "--accent-vivid": "#6366f1",
      "--accent-bright": isDark ? "#22d3ee" : "#06b6d4",
      "--accent-deep": "#4f46e5",
      "--accent-soft": isDark ? "rgba(99, 102, 241, 0.16)" : "rgba(99, 102, 241, 0.1)",
      "--accent-border": isDark ? "rgba(129, 140, 248, 0.44)" : "rgba(99, 102, 241, 0.34)",
      "--accent-text": isDark ? "#a5b4fc" : "#4f46e5",
      "--accent-btn-grad": "linear-gradient(135deg, #a855f7 0%, #6366f1 52%, #06b6d4 100%)",
      "--accent-btn-hover": "linear-gradient(135deg, #9333ea 0%, #4f46e5 52%, #0891b2 100%)",
      "--accent-btn-text": "#ffffff",
      "--accent-shadow": isDark ? "rgba(99, 102, 241, 0.32)" : "rgba(99, 102, 241, 0.24)",
      "--nav-pill-active-bg": "#4f46e5",
      "--nav-pill-active-text": "#ffffff",
      "--bg-hover": isDark ? "rgba(168, 85, 247, 0.09)" : "rgba(99, 102, 241, 0.06)",
      "--tool-selected": isDark ? "rgba(99, 102, 241, 0.16)" : "rgba(99, 102, 241, 0.1)",
      "--border-active": isDark ? "rgba(129, 140, 248, 0.58)" : "rgba(99, 102, 241, 0.52)",
      "--border-group": isDark ? "rgba(99, 102, 241, 0.28)" : "rgba(99, 102, 241, 0.24)",
      "--bg-stage-grad": isDark
        ? "radial-gradient(circle at 32% 20%, rgba(99, 102, 241, 0.12), transparent 52%), #09090b"
        : "radial-gradient(circle at 30% 20%, rgba(99, 102, 241, 0.07), transparent 52%), #f8f9fc",
    };
  }

  let primaryBtnHex = "#24344d";
  let vividAccentHex = "#2563eb";
  let logoStart = "#3b82f6";
  let logoMid = "#2563eb";
  let logoEnd = "#0ea5e9";

  switch (prefs.presetId) {
    case "slate-navy": {
      if (resolvedMode === "light") {
        primaryBtnHex = "#24344d";
        vividAccentHex = "#2563eb";
      } else {
        primaryBtnHex = "#2563eb";
        vividAccentHex = "#3b82f6";
      }
      logoStart = "#3b82f6";
      logoMid = "#2563eb";
      logoEnd = "#0ea5e9";
      break;
    }
    case "tech-blue": {
      primaryBtnHex = resolvedMode === "light" ? "#2563eb" : "#3b82f6";
      vividAccentHex = primaryBtnHex;
      logoStart = "#60a5fa";
      logoMid = "#2563eb";
      logoEnd = "#06b6d4";
      break;
    }
    case "emerald-vm": {
      primaryBtnHex = resolvedMode === "light" ? "#16a34a" : "#22c55e";
      vividAccentHex = primaryBtnHex;
      logoStart = "#4ade80";
      logoMid = "#22c55e";
      logoEnd = "#0d9488";
      break;
    }
    case "obsidian-mono": {
      primaryBtnHex = resolvedMode === "light" ? "#18181b" : "#e4e4e7";
      vividAccentHex = resolvedMode === "light" ? "#27272a" : "#d4d4d8";
      logoStart = "#a1a1aa";
      logoMid = "#71717a";
      logoEnd = "#38bdf8";
      break;
    }
    case "teal-cyan": {
      primaryBtnHex = resolvedMode === "light" ? "#0d9488" : "#14b8a6";
      vividAccentHex = primaryBtnHex;
      logoStart = "#2dd4bf";
      logoMid = "#0d9488";
      logoEnd = "#0284c7";
      break;
    }
    case "amber-warm": {
      primaryBtnHex = resolvedMode === "light" ? "#d97706" : "#f59e0b";
      vividAccentHex = primaryBtnHex;
      logoStart = "#fbbf24";
      logoMid = "#f59e0b";
      logoEnd = "#ea580c";
      break;
    }
    case "custom": {
      const baseHex = normalizeHexColor(prefs.customAccentHex, "#2563eb");
      primaryBtnHex =
        resolvedMode === "dark" && computeRelativeLuminance(baseHex) < 0.06
          ? adjustHexLightness(baseHex, 24, 18, 86)
          : baseHex;
      vividAccentHex = primaryBtnHex;
      logoStart = adjustHexLightness(primaryBtnHex, 14, 15, 90);
      logoMid = primaryBtnHex;
      logoEnd = adjustHexLightness(primaryBtnHex, -10, 10, 84);
      break;
    }
  }

  const isDark = resolvedMode === "dark";
  const btnLum = computeRelativeLuminance(primaryBtnHex);
  const btnTextHex = btnLum > 0.42 ? "#0f172a" : "#ffffff";
  const btnHoverHex =
    btnLum > 0.5
      ? adjustHexLightness(primaryBtnHex, -9, 8, 92)
      : adjustHexLightness(primaryBtnHex, isDark ? -7 : -8, 6, 92);
  const btnGradStart = adjustHexLightness(primaryBtnHex, 7, 8, 94);
  const btnGradEnd = adjustHexLightness(primaryBtnHex, -6, 6, 90);

  const btnFill =
    prefs.buttonStyle === "subtle-gradient"
      ? `linear-gradient(135deg, ${btnGradStart} 0%, ${btnGradEnd} 100%)`
      : primaryBtnHex;
  const btnHoverFill =
    prefs.buttonStyle === "subtle-gradient"
      ? `linear-gradient(135deg, ${primaryBtnHex} 0%, ${adjustHexLightness(btnGradEnd, -6, 5, 88)} 100%)`
      : btnHoverHex;

  const accentDeep = adjustHexLightness(vividAccentHex, -8, 8, 88);
  const accentBright = adjustHexLightness(vividAccentHex, 14, 16, 92);
  const accentText = ensureReadableAccentText(vividAccentHex, resolvedMode);

  return {
    "--brand-1": vividAccentHex,
    "--brand-2": accentDeep,
    "--brand-3": rgbaFromHex(vividAccentHex, isDark ? 0.18 : 0.1),
    "--brand-logo-1": logoStart,
    "--brand-logo-2": logoMid,
    "--brand-logo-3": logoEnd,
    "--accent": vividAccentHex,
    "--accent-vivid": vividAccentHex,
    "--accent-bright": accentBright,
    "--accent-deep": accentDeep,
    "--accent-soft": rgbaFromHex(vividAccentHex, isDark ? 0.16 : 0.09),
    "--accent-border": rgbaFromHex(vividAccentHex, isDark ? 0.44 : 0.32),
    "--accent-text": accentText,
    "--accent-btn-grad": btnFill,
    "--accent-btn-hover": btnHoverFill,
    "--accent-btn-text": btnTextHex,
    "--accent-shadow": rgbaFromHex(primaryBtnHex, isDark ? 0.28 : 0.18),
    "--nav-pill-active-bg": primaryBtnHex,
    "--nav-pill-active-text": btnTextHex,
    "--bg-hover": isDark ? "rgba(148, 163, 184, 0.10)" : rgbaFromHex(vividAccentHex, 0.055),
    "--tool-selected": rgbaFromHex(vividAccentHex, isDark ? 0.17 : 0.1),
    "--border-active": rgbaFromHex(vividAccentHex, isDark ? 0.56 : 0.48),
    "--border-group": rgbaFromHex(vividAccentHex, isDark ? 0.26 : 0.22),
    "--bg-stage-grad": isDark
      ? `radial-gradient(circle at 28% 18%, ${rgbaFromHex(vividAccentHex, 0.1)}, transparent 54%), #0b0f17`
      : `radial-gradient(circle at 28% 18%, ${rgbaFromHex(vividAccentHex, 0.06)}, transparent 54%), #f4f6f9`,
  };
}

export function applyThemePreferencesToDom(prefs: ThemePreferencesV2): ResolvedThemeMode {
  const resolved = resolveEffectiveThemeMode(prefs.mode);
  if (typeof document === "undefined") return resolved;
  const root = document.documentElement;
  root.setAttribute("data-theme", resolved);
  root.setAttribute("data-palette", prefs.presetId);
  root.style.colorScheme = resolved;
  const tokens = deriveThemeCssTokens(prefs, resolved);
  for (const [key, val] of Object.entries(tokens)) {
    root.style.setProperty(key, val);
  }
  return resolved;
}

export function saveThemePreferences(
  prefs: ThemePreferencesV2,
  options?: { silentEvent?: boolean }
): ResolvedThemeMode {
  const clean: ThemePreferencesV2 = {
    ...sanitizeThemePreferences(prefs),
    updatedAtMs: prefs.updatedAtMs > 0 ? prefs.updatedAtMs : Date.now(),
  };
  const resolved = applyThemePreferencesToDom(clean);
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(THEME_V2_STORAGE_KEY, JSON.stringify(clean));
      window.localStorage.setItem(LEGACY_THEME_STORAGE_KEY, resolved);
    } catch {
      // Ignore storage quota errors
    }
    if (!options?.silentEvent) {
      window.dispatchEvent(new CustomEvent(THEME_V2_SYNC_EVENT, { detail: clean }));
    }
  }
  return resolved;
}

export function initThemeOnBoot(): {
  prefs: ThemePreferencesV2;
  resolved: ResolvedThemeMode;
} {
  const prefs = loadThemePreferences();
  const resolved = applyThemePreferencesToDom(prefs);
  return { prefs, resolved };
}
