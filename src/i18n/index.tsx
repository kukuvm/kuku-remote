/// <reference types="vite/client" />
import React, { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import { listenHostEvent, remoteApi } from "../api/remote";
import enUS from "./locales/en-US.json";

export type TextDirection = "ltr" | "rtl";

export interface LocaleMeta {
  code: string;
  name: string;
  nativeName: string;
  androidLocale: string;
  dir: TextDirection;
  fallback?: string;
}

export type TranslationBundle = typeof enUS;
export type TranslationVars = Record<string, string | number | null | undefined>;

type DotJoin<K, P> = K extends string | number
  ? P extends string | number
    ? `${K}.${P}`
    : never
  : never;

type NestedLeafKeys<T> = {
  [K in Exclude<keyof T, "_meta"> & (string | number)]: T[K] extends Record<string, unknown>
    ? DotJoin<K, NestedLeafKeys<T[K]>>
    : `${K}`;
}[Exclude<keyof T, "_meta"> & (string | number)];

export type TranslationKey = NestedLeafKeys<TranslationBundle>;

const STORAGE_LANG_KEY = "kuku_remote_ui_language";
const ROOT_FALLBACK_LANGUAGE = "en-US";

function detectHostSystemLocale(): string {
  if (typeof navigator === "undefined") return ROOT_FALLBACK_LANGUAGE;
  const candidates = [
    ...(Array.isArray(navigator.languages) ? navigator.languages : []),
    navigator.language,
  ].filter((v): v is string => typeof v === "string" && v.trim().length > 0);
  return candidates[0] ?? ROOT_FALLBACK_LANGUAGE;
}

const rawModules = import.meta.glob<Record<string, unknown>>("./locales/*.json", {
  eager: true,
  import: "default",
});

const LOCALES_MAP: Record<string, Record<string, unknown>> = {};
const AVAILABLE_LOCALES_LIST: LocaleMeta[] = [];

for (const [path, mod] of Object.entries(rawModules)) {
  const filenameCode = path.split("/").pop()?.replace(/\.json$/i, "") ?? "";
  const rawMeta = (mod._meta ?? {}) as Partial<LocaleMeta>;
  const code = (rawMeta.code || filenameCode).trim();
  if (!code) continue;
  LOCALES_MAP[code] = mod;
  AVAILABLE_LOCALES_LIST.push({
    code,
    name: rawMeta.name || code,
    nativeName: rawMeta.nativeName || rawMeta.name || code,
    androidLocale: rawMeta.androidLocale || code,
    dir: rawMeta.dir === "rtl" ? "rtl" : "ltr",
    fallback: rawMeta.fallback,
  });
}

AVAILABLE_LOCALES_LIST.sort((a, b) => {
  const rank = (c: string) => (c === "zh-CN" ? 0 : c === "en-US" ? 1 : 2);
  const diff = rank(a.code) - rank(b.code);
  return diff !== 0 ? diff : a.code.localeCompare(b.code);
});

export const AVAILABLE_LOCALES: LocaleMeta[] = AVAILABLE_LOCALES_LIST;

export function normalizeLocaleCode(raw?: string | null): string {
  const clean = (raw ?? "").trim().replace(/_/g, "-");
  if (!clean) return ROOT_FALLBACK_LANGUAGE;
  if (LOCALES_MAP[clean]) return clean;
  const lower = clean.toLowerCase();
  const exactCi = AVAILABLE_LOCALES_LIST.find(
    (l) => l.code.toLowerCase() === lower || l.androidLocale.toLowerCase() === lower
  );
  if (exactCi) return exactCi.code;
  const primary = lower.split("-")[0];
  const primaryMatch = AVAILABLE_LOCALES_LIST.find(
    (l) => l.code.toLowerCase().split("-")[0] === primary
  );
  return primaryMatch?.code ?? ROOT_FALLBACK_LANGUAGE;
}

function lookupNested(obj: Record<string, unknown> | undefined, key: string): string | undefined {
  if (!obj) return undefined;
  let cur: unknown = obj;
  for (const part of key.split(".")) {
    if (!cur || typeof cur !== "object") return undefined;
    cur = (cur as Record<string, unknown>)[part];
  }
  return typeof cur === "string" ? cur : undefined;
}

function interpolate(template: string, vars?: TranslationVars): string {
  if (!vars) return template;
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (_, k: string) => {
    const val = vars[k];
    return val === undefined || val === null ? "" : String(val);
  });
}

export function translateDirect(
  language: string,
  key: TranslationKey | (string & {}),
  vars?: TranslationVars
): string {
  const norm = normalizeLocaleCode(language);
  const raw =
    lookupNested(LOCALES_MAP[norm], key) ??
    lookupNested(LOCALES_MAP[ROOT_FALLBACK_LANGUAGE], key) ??
    lookupNested(enUS as unknown as Record<string, unknown>, key) ??
    key;
  return interpolate(raw, vars);
}

interface I18nContextValue {
  language: string;
  setLanguage: (nextLang: string) => void;
  t: (key: TranslationKey | (string & {}), vars?: TranslationVars) => string;
  locales: LocaleMeta[];
}

const I18nContext = createContext<I18nContextValue>({
  language: ROOT_FALLBACK_LANGUAGE,
  setLanguage: () => {},
  t: (key, vars) => translateDirect(ROOT_FALLBACK_LANGUAGE, key, vars),
  locales: AVAILABLE_LOCALES,
});

function readQueryLanguageOverride(): string | null {
  if (typeof window === "undefined") return null;
  try {
    const q = new URLSearchParams(window.location.search).get("lang");
    return q && q.trim() ? q.trim() : null;
  } catch {
    return null;
  }
}

export function I18nProvider({ children }: { children: React.ReactNode }) {
  const [language, setLanguageState] = useState<string>(() => {
    const queryLang = readQueryLanguageOverride();
    if (queryLang) {
      return normalizeLocaleCode(queryLang);
    }
    try {
      return normalizeLocaleCode(localStorage.getItem(STORAGE_LANG_KEY) || detectHostSystemLocale());
    } catch {
      return normalizeLocaleCode(detectHostSystemLocale());
    }
  });

  useEffect(() => {
    const meta = AVAILABLE_LOCALES_LIST.find((l) => l.code === language);
    if (typeof document !== "undefined") {
      document.documentElement.lang = language;
      document.documentElement.dir = meta?.dir ?? "ltr";
    }
  }, [language]);

  // Inherit persisted host app language across isolated WebView2 profiles (`--crash-dialog`)
  // and migrate existing localStorage language to `<data_dir>/ui_preferences.json`.
  useEffect(() => {
    let active = true;
    const queryLang = readQueryLanguageOverride();
    void remoteApi
      .getUiPreferences()
      .then((prefs) => {
        if (!active) return;
        if (prefs?.language && prefs.language.trim()) {
          const code = normalizeLocaleCode(prefs.language);
          if (!queryLang) {
            setLanguageState(code);
          }
          try {
            localStorage.setItem(STORAGE_LANG_KEY, code);
          } catch {
            // ignore
          }
        } else if (!queryLang) {
          // Persist the main app's resolved language so `--crash-dialog` always inherits it.
          const initCode = normalizeLocaleCode(
            (() => {
              try {
                return localStorage.getItem(STORAGE_LANG_KEY) || detectHostSystemLocale();
              } catch {
                return detectHostSystemLocale();
              }
            })()
          );
          void remoteApi.syncUiPreferences(initCode, null).catch(() => {});
        }
      })
      .catch(() => {});

    let unlisten: (() => void) | undefined;
    void listenHostEvent<{ language?: string | null }>("kuku-ui-preferences-updated", (ev) => {
      if (ev.payload?.language) {
        const next = normalizeLocaleCode(ev.payload.language);
        setLanguageState(next);
        try {
          localStorage.setItem(STORAGE_LANG_KEY, next);
        } catch {
          // ignore
        }
      }
    })
      .then((fn) => {
        if (!active) fn();
        else unlisten = fn;
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const onStorage = (ev: StorageEvent) => {
      if (ev.key === STORAGE_LANG_KEY && ev.newValue) {
        setLanguageState(normalizeLocaleCode(ev.newValue));
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  const setLanguage = useCallback((nextLang: string) => {
    const code = normalizeLocaleCode(nextLang);
    setLanguageState(code);
    try {
      localStorage.setItem(STORAGE_LANG_KEY, code);
    } catch {
      // ignore
    }
    void remoteApi.syncUiPreferences(code, null).catch(() => {});
  }, []);

  const t = useCallback(
    (key: TranslationKey | (string & {}), vars?: TranslationVars) =>
      translateDirect(language, key, vars),
    [language]
  );

  const value = useMemo(
    () => ({ language, setLanguage, t, locales: AVAILABLE_LOCALES }),
    [language, setLanguage, t]
  );

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  return useContext(I18nContext);
}
