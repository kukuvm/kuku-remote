import { useCallback, useEffect, useState } from "react";
import {
  sanitizeThemePreferences,
  type ThemePreferencesV2,
} from "../theme/themeEngine";

/**
 * Per-device user metadata (`remark` alias, `favorite` pin, `lastConnectedAtMs`) stored locally
 * in `localStorage` (`kuku-remote-device-meta-v1`) so offline & self-hosted `kuku-relay` sessions
 * work with zero cloud dependency, AND seamlessly merged with `AccountSessionView.client_prefs_json`
 * when signed into `control-remote.kukuvm.com`.
 */
export interface DeviceUserMetadata {
  remark?: string;
  favorite?: boolean;
  lastConnectedAtMs?: number;
  updatedAtMs: number;
}

export type DeviceUserMetaMap = Record<string, DeviceUserMetadata>;

export interface CloudClientPreferencesPayload {
  version: 1;
  updatedAtMs: number;
  theme?: ThemePreferencesV2;
  devices?: DeviceUserMetaMap;
}

export const DEVICE_META_STORAGE_KEY = "kuku-remote-device-meta-v1";
export const LEGACY_DEVICE_ALIASES_KEY = "kuku.remote.deviceAliases.v1";
export const DEVICE_META_SYNC_EVENT = "kuku:device-meta-sync";

export function loadDeviceUserMetaMap(): DeviceUserMetaMap {
  if (typeof window === "undefined") return {};
  const out: DeviceUserMetaMap = {};
  try {
    const raw = window.localStorage.getItem(DEVICE_META_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed && typeof parsed === "object") {
        for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
          if (!k || !v || typeof v !== "object") continue;
          const rec = v as Partial<DeviceUserMetadata>;
          out[k] = {
            remark: typeof rec.remark === "string" ? rec.remark.trim().slice(0, 48) : undefined,
            favorite: Boolean(rec.favorite),
            lastConnectedAtMs:
              typeof rec.lastConnectedAtMs === "number" && Number.isFinite(rec.lastConnectedAtMs)
                ? rec.lastConnectedAtMs
                : undefined,
            updatedAtMs:
              typeof rec.updatedAtMs === "number" && Number.isFinite(rec.updatedAtMs)
                ? rec.updatedAtMs
                : 0,
          };
        }
      }
    }
  } catch {
    // Ignore corrupted storage
  }

  // Non-destructively migrate mobile-only legacy aliases (`kuku.remote.deviceAliases.v1`)
  // into unified `kuku-remote-device-meta-v1` so remarks set on mobile sync with desktop via Cloud.
  try {
    const legacyRaw = window.localStorage.getItem(LEGACY_DEVICE_ALIASES_KEY);
    if (legacyRaw) {
      const legacyParsed = JSON.parse(legacyRaw) as unknown;
      if (legacyParsed && typeof legacyParsed === "object") {
        let migrated = false;
        const now = Date.now();
        for (const [k, v] of Object.entries(legacyParsed as Record<string, unknown>)) {
          if (!k || typeof v !== "string") continue;
          const trimmed = v.trim().slice(0, 48);
          if (!trimmed) continue;
          const existing = out[k];
          if (!existing || (!existing.remark && (existing.updatedAtMs ?? 0) === 0)) {
            out[k] = {
              remark: trimmed,
              favorite: existing?.favorite ?? false,
              lastConnectedAtMs: existing?.lastConnectedAtMs,
              updatedAtMs: existing?.updatedAtMs || now,
            };
            migrated = true;
          }
        }
        if (migrated) {
          saveDeviceUserMetaMap(out, { silentEvent: true });
        }
      }
    }
  } catch {
    // Ignore legacy parse errors
  }

  return out;
}

export function saveDeviceUserMetaMap(
  map: DeviceUserMetaMap,
  options?: { silentEvent?: boolean }
): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(DEVICE_META_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore storage quota errors
  }
  if (!options?.silentEvent) {
    window.dispatchEvent(new CustomEvent(DEVICE_META_SYNC_EVENT, { detail: map }));
  }
}

/**
 * Last-Write-Wins (`updatedAtMs`) CRDT-style per-device merge between local and cloud preferences.
 */
export function mergeDeviceUserMetaMaps(
  localMap: DeviceUserMetaMap,
  remoteMap: DeviceUserMetaMap | undefined
): { merged: DeviceUserMetaMap; changedLocal: boolean } {
  if (!remoteMap) return { merged: localMap, changedLocal: false };
  const merged: DeviceUserMetaMap = { ...localMap };
  let changedLocal = false;
  for (const [deviceId, remoteEntry] of Object.entries(remoteMap)) {
    if (!deviceId || !remoteEntry || typeof remoteEntry !== "object") continue;
    const cur = merged[deviceId];
    const remoteTs = typeof remoteEntry.updatedAtMs === "number" ? remoteEntry.updatedAtMs : 0;
    const localTs = cur?.updatedAtMs ?? -1;
    if (!cur || remoteTs > localTs) {
      merged[deviceId] = {
        remark:
          typeof remoteEntry.remark === "string"
            ? remoteEntry.remark.trim().slice(0, 48)
            : undefined,
        favorite: Boolean(remoteEntry.favorite),
        lastConnectedAtMs:
          typeof remoteEntry.lastConnectedAtMs === "number"
            ? Math.max(remoteEntry.lastConnectedAtMs, cur?.lastConnectedAtMs ?? 0)
            : cur?.lastConnectedAtMs,
        updatedAtMs: remoteTs,
      };
      changedLocal = true;
    }
  }
  return { merged, changedLocal };
}

export function serializeCloudClientPreferences(
  theme: ThemePreferencesV2,
  devices: DeviceUserMetaMap
): string {
  // Prune empty tombstones older than active entries to keep payload compact (< 16 KiB)
  const compactDevices: DeviceUserMetaMap = {};
  const entries = Object.entries(devices)
    .filter(([, meta]) => Boolean(meta.remark) || Boolean(meta.favorite) || (meta.updatedAtMs ?? 0) > 0)
    .sort((a, b) => (b[1].updatedAtMs ?? 0) - (a[1].updatedAtMs ?? 0))
    .slice(0, 160);
  for (const [id, meta] of entries) {
    compactDevices[id] = meta;
  }
  const payload: CloudClientPreferencesPayload = {
    version: 1,
    updatedAtMs: Date.now(),
    theme,
    devices: compactDevices,
  };
  return JSON.stringify(payload);
}

export function parseCloudClientPreferences(
  rawJson: string | null | undefined
): CloudClientPreferencesPayload | null {
  if (!rawJson || !rawJson.trim()) return null;
  try {
    const parsed = JSON.parse(rawJson) as Partial<CloudClientPreferencesPayload>;
    if (!parsed || typeof parsed !== "object") return null;
    return {
      version: 1,
      updatedAtMs: typeof parsed.updatedAtMs === "number" ? parsed.updatedAtMs : 0,
      theme: parsed.theme ? sanitizeThemePreferences(parsed.theme) : undefined,
      devices:
        parsed.devices && typeof parsed.devices === "object" ? parsed.devices : undefined,
    };
  } catch {
    return null;
  }
}

/**
 * Formats an offline `last_seen_ms` epoch timestamp into human-friendly localized relative duration
 * (e.g. `"14分钟前"` / `"2小时前"` / `"3天前"`). Returns `""` if `lastSeenMs` is missing or invalid.
 */
export function formatRelativeOfflineAgo(
  lastSeenMs: number | null | undefined,
  nowMs: number,
  t: (key: string, params?: Record<string, string | number>) => string
): string {
  if (!lastSeenMs || !Number.isFinite(lastSeenMs) || lastSeenMs <= 0) return "";
  const diffSecs = Math.max(0, Math.floor((nowMs - lastSeenMs) / 1000));
  if (diffSecs < 60) {
    return t("bento.offlineJustNow");
  }
  const mins = Math.floor(diffSecs / 60);
  if (mins < 60) {
    return t("bento.offlineMinsAgo", { count: mins });
  }
  const hours = Math.floor(mins / 60);
  if (hours < 24) {
    return t("bento.offlineHoursAgo", { count: hours });
  }
  const days = Math.floor(hours / 24);
  return t("bento.offlineDaysAgo", { count: days });
}

export function formatBytesHuman(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let val = bytes;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val >= 100 || idx === 0 ? Math.round(val) : val.toFixed(1)} ${units[idx]}`;
}

export function formatRateBytesPerSec(bps: number | null | undefined): string {
  if (bps === null || bps === undefined || !Number.isFinite(bps) || bps < 0) return "—";
  if (bps < 1024) return `${Math.round(bps)} B/s`;
  if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(bps >= 10 * 1024 ? 0 : 1)} KB/s`;
  return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
}

export function useDeviceUserMetadata(onLocalMutate?: (nextMap: DeviceUserMetaMap) => void) {
  const [metaMap, setMetaMap] = useState<DeviceUserMetaMap>(() => loadDeviceUserMetaMap());

  useEffect(() => {
    if (typeof window === "undefined") return;
    const reload = () => setMetaMap(loadDeviceUserMetaMap());
    const onStorage = (ev: StorageEvent) => {
      if (!ev.key || ev.key === DEVICE_META_STORAGE_KEY) {
        reload();
      }
    };
    window.addEventListener("storage", onStorage);
    window.addEventListener(DEVICE_META_SYNC_EVENT, reload);
    return () => {
      window.removeEventListener("storage", onStorage);
      window.removeEventListener(DEVICE_META_SYNC_EVENT, reload);
    };
  }, []);

  const setDeviceRemark = useCallback(
    (deviceId: string, remark: string) => {
      const clean = remark.trim().slice(0, 48);
      setMetaMap((prev) => {
        const cur = prev[deviceId];
        const next: DeviceUserMetaMap = {
          ...prev,
          [deviceId]: {
            ...cur,
            remark: clean || undefined,
            updatedAtMs: Date.now(),
          },
        };
        saveDeviceUserMetaMap(next);
        onLocalMutate?.(next);
        return next;
      });
    },
    [onLocalMutate]
  );

  const toggleDeviceFavorite = useCallback(
    (deviceId: string) => {
      setMetaMap((prev) => {
        const cur = prev[deviceId];
        const nextFav = !cur?.favorite;
        const next: DeviceUserMetaMap = {
          ...prev,
          [deviceId]: {
            ...cur,
            favorite: nextFav,
            updatedAtMs: Date.now(),
          },
        };
        saveDeviceUserMetaMap(next);
        onLocalMutate?.(next);
        return next;
      });
    },
    [onLocalMutate]
  );

  const touchDeviceConnected = useCallback((deviceId: string) => {
    setMetaMap((prev) => {
      const cur = prev[deviceId];
      const now = Date.now();
      const next: DeviceUserMetaMap = {
        ...prev,
        [deviceId]: {
          ...cur,
          lastConnectedAtMs: now,
          updatedAtMs: cur?.updatedAtMs ?? now,
        },
      };
      saveDeviceUserMetaMap(next);
      return next;
    });
  }, []);

  return {
    metaMap,
    setMetaMap,
    setDeviceRemark,
    toggleDeviceFavorite,
    touchDeviceConnected,
  };
}
