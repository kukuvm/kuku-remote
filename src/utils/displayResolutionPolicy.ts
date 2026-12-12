/**
 * Three-mode display resolution persistence engine for KuKu Remote (`docs/08` §2.2 & `docs/kuku-remote/ui-spec.md` §3).
 *
 * Scopes when adjusting a controlled host's screen resolution:
 * - `temporary` (`临时调整`): Applies only to the current remote session; reverts on disconnect and does not affect future connections.
 * - `on_connect` (`每次连接调整`): Applies now and automatically re-applies on every subsequent connection/reconnection to `(hostId, targetId)` (while still restoring the host's physical monitor on disconnect).
 * - `permanent` (`永久调整`): Directly commits the display resolution to the controlled host OS (`SetDisplayResolution { permanent: true }`) without reverting on disconnect.
 */

export type DisplayResolutionScope = "temporary" | "on_connect" | "permanent";

export type DisplayResolutionTargetKind = "fixed" | "fit_window" | "match_mobile" | "restore";

export interface DisplayResolutionRequestSpec {
  kind: DisplayResolutionTargetKind;
  width: number;
  height: number;
  hiDpi: boolean | null;
  displayLabel?: string;
}

export interface SavedDisplayResolutionPolicy {
  scope: "on_connect" | "permanent";
  kind: "fixed" | "fit_window" | "match_mobile";
  width: number;
  height: number;
  hiDpi: boolean | null;
  /**
   * True when the remote host is an older build that did not natively commit `[permanent]`
   * (so the controller automatically re-applies on reconnect to preserve permanent semantics).
   */
  legacyHostFallback?: boolean;
  updatedAtMs: number;
}

export const DISPLAY_RES_POLICIES_STORAGE_KEY = "kuku-remote-display-res-policies-v1";
const POLICY_CHANGED_EVENT = "kuku-display-res-policy-changed";

export function buildDisplayResolutionPolicyKey(hostId: string, targetId: string): string {
  const hid = String(hostId || "").trim();
  const tid = String(targetId || "").trim() || "display-0";
  return hid ? `${hid}::${tid}` : "";
}

function isValidSavedPolicy(raw: unknown): raw is SavedDisplayResolutionPolicy {
  if (!raw || typeof raw !== "object") return false;
  const r = raw as Record<string, unknown>;
  if (r.scope !== "on_connect" && r.scope !== "permanent") return false;
  if (r.kind !== "fixed" && r.kind !== "fit_window" && r.kind !== "match_mobile") return false;
  if (typeof r.width !== "number" || !Number.isFinite(r.width) || r.width < 0) return false;
  if (typeof r.height !== "number" || !Number.isFinite(r.height) || r.height < 0) return false;
  if (r.kind !== "fit_window" && (r.width <= 0 || r.height <= 0)) return false;
  if (r.hiDpi !== null && r.hiDpi !== undefined && typeof r.hiDpi !== "boolean") return false;
  return true;
}

export function loadAllDisplayResolutionPolicies(): Record<string, SavedDisplayResolutionPolicy> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(DISPLAY_RES_POLICIES_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const out: Record<string, SavedDisplayResolutionPolicy> = {};
    for (const [k, v] of Object.entries(parsed as Record<string, unknown>)) {
      if (k && isValidSavedPolicy(v)) {
        out[k] = {
          scope: v.scope,
          kind: v.kind,
          width: Math.round(v.width),
          height: Math.round(v.height),
          hiDpi: typeof v.hiDpi === "boolean" ? v.hiDpi : null,
          legacyHostFallback: Boolean(v.legacyHostFallback),
          updatedAtMs: typeof v.updatedAtMs === "number" ? v.updatedAtMs : 0,
        };
      }
    }
    return out;
  } catch {
    return {};
  }
}

function writeAllDisplayResolutionPolicies(
  nextMap: Record<string, SavedDisplayResolutionPolicy>
): void {
  if (typeof window === "undefined") return;
  try {
    const keys = Object.keys(nextMap);
    if (keys.length === 0) {
      window.localStorage.removeItem(DISPLAY_RES_POLICIES_STORAGE_KEY);
    } else {
      window.localStorage.setItem(DISPLAY_RES_POLICIES_STORAGE_KEY, JSON.stringify(nextMap));
    }
    window.dispatchEvent(new CustomEvent(POLICY_CHANGED_EVENT));
  } catch {
    // ignore storage quota errors
  }
}

export function getSavedDisplayResolutionPolicy(
  hostId: string,
  targetId: string
): SavedDisplayResolutionPolicy | null {
  const key = buildDisplayResolutionPolicyKey(hostId, targetId);
  if (!key) return null;
  const map = loadAllDisplayResolutionPolicies();
  return map[key] ?? null;
}

export function clearSavedDisplayResolutionPolicy(hostId: string, targetId: string): void {
  const key = buildDisplayResolutionPolicyKey(hostId, targetId);
  if (!key) return;
  const map = loadAllDisplayResolutionPolicies();
  if (!(key in map)) return;
  delete map[key];
  writeAllDisplayResolutionPolicies(map);
}

/**
 * Checks whether the controlled host natively committed a `permanent: true` display change
 * (eliminating disconnect rollback on the host itself).
 */
export function didHostAckPermanentResolution(
  detail: string | null | undefined,
  freshOriginal?: [number, number] | null,
  freshCurrent?: [number, number] | null
): boolean {
  if (typeof detail === "string" && detail.includes("[permanent]")) {
    return true;
  }
  if (
    freshOriginal &&
    freshCurrent &&
    freshCurrent[0] > 0 &&
    freshCurrent[1] > 0 &&
    freshOriginal[0] === freshCurrent[0] &&
    freshOriginal[1] === freshCurrent[1]
  ) {
    return true;
  }
  return false;
}

/**
 * Persists (or leaves untouched for `temporary`) the user's chosen resolution scope:
 * - `temporary`: Never writes or mutates `localStorage`, so future connections remain unaffected.
 * - `on_connect`: Saves per-host/target rule so every subsequent connect/reconnect auto-applies it
 *   (or clears the rule when `spec.kind === "restore"`).
 * - `permanent`: Replaces any prior `on_connect` rule with permanent metadata (and sets
 *   `legacyHostFallback` if an older host binary did not yet support native `permanent: true`).
 */
export function commitDisplayResolutionPolicyChoice(params: {
  hostId: string;
  targetId: string;
  scope: DisplayResolutionScope;
  spec: DisplayResolutionRequestSpec;
  hostAckPermanent?: boolean;
}): SavedDisplayResolutionPolicy | null {
  const key = buildDisplayResolutionPolicyKey(params.hostId, params.targetId);
  if (!key) return null;

  if (params.scope === "temporary") {
    return getSavedDisplayResolutionPolicy(params.hostId, params.targetId);
  }

  const map = loadAllDisplayResolutionPolicies();
  if (params.spec.kind === "restore") {
    if (key in map) {
      delete map[key];
      writeAllDisplayResolutionPolicies(map);
    }
    return null;
  }

  const entry: SavedDisplayResolutionPolicy = {
    scope: params.scope,
    kind: params.spec.kind,
    width: Math.max(0, Math.round(params.spec.width)),
    height: Math.max(0, Math.round(params.spec.height)),
    hiDpi: typeof params.spec.hiDpi === "boolean" ? params.spec.hiDpi : null,
    ...(params.scope === "permanent"
      ? { legacyHostFallback: params.hostAckPermanent === false }
      : {}),
    updatedAtMs: Date.now(),
  };
  map[key] = entry;
  writeAllDisplayResolutionPolicies(map);
  return entry;
}

/**
 * Returns true when the controller should automatically push the saved resolution upon connecting
 * or reconnecting (`on_connect` rules, plus `permanent` fallback for older un-upgraded hosts).
 */
export function shouldAutoApplyPolicyOnConnect(
  policy: SavedDisplayResolutionPolicy | null | undefined
): boolean {
  if (!policy) return false;
  if (policy.scope === "on_connect") return true;
  if (policy.scope === "permanent" && policy.legacyHostFallback) return true;
  return false;
}

export function subscribeDisplayResolutionPolicyChanges(listener: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (ev: StorageEvent) => {
    if (!ev.key || ev.key === DISPLAY_RES_POLICIES_STORAGE_KEY) {
      listener();
    }
  };
  window.addEventListener("storage", onStorage);
  window.addEventListener(POLICY_CHANGED_EVENT, listener);
  return () => {
    window.removeEventListener("storage", onStorage);
    window.removeEventListener(POLICY_CHANGED_EVENT, listener);
  };
}
