import type {
  ConnectedHostView,
  DiscoveredPeer,
  MeshNodeSummary,
  RemoteNodeKind,
  RemoteTargetSummary,
  SavedHostBookmark,
} from "../types/remote";

/** Persistent storage key for Screen Wall v2 configuration and pinned devices. */
export const SCREEN_WALL_STORAGE_KEY = "kuku-remote-screen-wall-v2";

/** Legacy storage key purged automatically when loading Screen Wall v2 state. */
export const LEGACY_WALL_TARGETS_KEY = "kuku-remote-wall-targets";

/** Supported column layout presets for the Screen Wall command matrix. */
export type WallGridPreset = "auto" | "2x2" | "3x3" | "4x4";

/** Snapshot polling cadence in milliseconds (`0` pauses background polling). */
export type WallRefreshIntervalMs = 1000 | 3000 | 5000 | 0;

/** Aspect fit mode applied to monitor preview stages. */
export type WallAspectFit = "contain" | "cover";

/** Normalized OS / runtime family for vector badges and capability defaults. */
export type WallPlatformKind =
  | "windows"
  | "macos"
  | "linux"
  | "android"
  | "harmony"
  | "vm";

/** Persisted Screen Wall pin entry saved in local storage. */
export interface PersistedWallItem {
  key: string;
  hostId: string;
  targetId: string;
  label: string;
  platform: string;
  nodeKind?: RemoteNodeKind;
  savedAddr?: string | null;
  addedAtMs: number;
}

/** Complete persisted configuration for the desktop Screen Wall. */
export interface ScreenWallConfig {
  items: PersistedWallItem[];
  gridPreset: WallGridPreset;
  refreshIntervalMs: WallRefreshIntervalMs;
  aspectFit: WallAspectFit;
  autoConnectOnline: boolean;
}

/** Live runtime lifecycle state of a resolved Screen Wall tile. */
export type WallTileState =
  | "live"
  | "connected_stopped"
  | "connecting"
  | "ready_unconnected"
  | "offline";

/** Fully hydrated Screen Wall tile combining persisted config with live mesh state. */
export interface ResolvedWallTile {
  item: PersistedWallItem;
  state: WallTileState;
  host: ConnectedHostView | null;
  target: RemoteTargetSummary | null;
  cloudNode: MeshNodeSummary | null;
  lanPeer: DiscoveredPeer | null;
  bookmark: SavedHostBookmark | null;
  displayTitle: string;
  subtitle: string;
  platformKind: WallPlatformKind;
  isPortrait: boolean;
  isHeadlessServer: boolean;
  requiresPin: boolean;
  thumbnailUrl?: string;
}

/** Selectable candidate device or display row inside the Screen Wall device picker. */
export interface WallCandidateDevice {
  key: string;
  hostId: string;
  targetId: string;
  label: string;
  subtitle: string;
  platform: string;
  platformKind: WallPlatformKind;
  nodeKind?: RemoteNodeKind;
  savedAddr?: string | null;
  online: boolean;
  connected: boolean;
  pinned: boolean;
}

/** Default Screen Wall configuration used when no persisted state exists. */
export const DEFAULT_SCREEN_WALL_CONFIG: ScreenWallConfig = {
  items: [],
  gridPreset: "auto",
  refreshIntervalMs: 3000,
  aspectFit: "contain",
  autoConnectOnline: true,
};

const VALID_GRID_PRESETS: readonly WallGridPreset[] = ["auto", "2x2", "3x3", "4x4"];
const VALID_REFRESH_INTERVALS: readonly WallRefreshIntervalMs[] = [1000, 3000, 5000, 0];
const VALID_ASPECT_FITS: readonly WallAspectFit[] = ["contain", "cover"];
const VALID_NODE_KINDS: readonly RemoteNodeKind[] = [
  "kuku_vm_instance",
  "android_device",
  "windows_desktop",
  "mac_os_desktop",
  "linux_desktop",
  "linux_server",
  "harmony_os_mobile",
  "harmony_os_desktop",
];

function isValidNodeKind(val: unknown): val is RemoteNodeKind {
  return typeof val === "string" && (VALID_NODE_KINDS as readonly string[]).includes(val);
}

function isPrimaryDisplayTargetId(targetId: string): boolean {
  return (
    targetId === "primary" ||
    targetId === "display-0" ||
    targetId === "main" ||
    targetId === "default" ||
    targetId === "screen-0"
  );
}

function isGenericDisplayName(name: string): boolean {
  const trimmed = name.trim();
  if (!trimmed) return true;
  return (
    /^display\s*\d+/i.test(trimmed) ||
    /^screen\s*\d+/i.test(trimmed) ||
    /^monitor\s*\d+/i.test(trimmed) ||
    /^(primary|main|default)$/i.test(trimmed)
  );
}

function cleanDisplaySuffix(name: string): string {
  return name.trim().replace(/\s*\(primary\)\s*$/i, "").trim();
}

/**
 * Formats a human-readable platform name (`macOS`, `Windows`, `Android`, etc.) instead of raw lowercase slugs.
 */
export function formatWallPlatformName(
  rawPlatform: string,
  platformKind: WallPlatformKind
): string {
  if (platformKind === "vm") {
    const p = rawPlatform.toLowerCase();
    if (p.includes("mac") || p.includes("darwin")) return "KuKuVM (macOS)";
    return "KuKuVM";
  }
  if (platformKind === "macos") return "macOS";
  if (platformKind === "windows") return "Windows";
  if (platformKind === "android") return "Android";
  if (platformKind === "harmony") return "HarmonyOS";
  if (platformKind === "linux") return "Linux";
  return rawPlatform || "Device";
}

/**
 * Formats a clear, unambiguous title combining `hostName` and `targetName` so generic single-monitor
 * names like `"Display 1 (Primary)"` never mask the actual machine name.
 */
export function formatHostTargetTitle(
  hostName: string,
  targetName: string,
  targetCount: number,
  isVm: boolean
): string {
  const cleanHost = hostName.trim();
  const cleanTarget = targetName.trim();
  if (!cleanTarget || isGenericDisplayName(cleanTarget)) {
    if (targetCount > 1 && cleanTarget) {
      const disp = cleanDisplaySuffix(cleanTarget);
      return cleanHost ? `${cleanHost} · ${disp}` : disp;
    }
    return cleanHost || cleanDisplaySuffix(cleanTarget);
  }
  if (isVm) {
    if (!cleanHost || cleanTarget.toLowerCase().includes(cleanHost.toLowerCase())) {
      return cleanTarget;
    }
    return `${cleanHost} · ${cleanTarget}`;
  }
  if (cleanTarget === cleanHost || cleanTarget.toLowerCase().includes(cleanHost.toLowerCase())) {
    return cleanTarget;
  }
  if (targetCount > 1 && cleanHost) {
    return `${cleanHost} · ${cleanTarget}`;
  }
  return cleanHost || cleanTarget;
}

/**
 * Builds the canonical composite key for a Screen Wall item (`${hostId}::${targetId}`).
 */
export function makeWallItemKey(hostId: string, targetId: string): string {
  return `${hostId}::${targetId}`;
}

/**
 * Classifies an OS platform string and optional `RemoteNodeKind` into `WallPlatformKind`.
 */
export function detectWallPlatformKind(
  osPlatform: string,
  nodeKind?: string | null,
  isVm = false
): WallPlatformKind {
  if (isVm || nodeKind === "kuku_vm_instance") {
    return "vm";
  }
  const lower = (osPlatform || "").toLowerCase();
  if (
    nodeKind === "harmony_os_mobile" ||
    nodeKind === "harmony_os_desktop" ||
    lower.includes("harmony") ||
    lower.includes("ohos")
  ) {
    return "harmony";
  }
  if (nodeKind === "windows_desktop" || lower.includes("win")) {
    return "windows";
  }
  if (nodeKind === "mac_os_desktop" || lower.includes("mac") || lower.includes("darwin")) {
    return "macos";
  }
  if (
    nodeKind === "linux_desktop" ||
    nodeKind === "linux_server" ||
    lower.includes("linux")
  ) {
    return "linux";
  }
  return "android";
}

/**
 * Loads and validates `ScreenWallConfig` from `localStorage`, purging stale legacy keys.
 */
export function loadScreenWallConfig(): ScreenWallConfig {
  if (typeof window === "undefined") {
    return { ...DEFAULT_SCREEN_WALL_CONFIG, items: [] };
  }

  try {
    window.localStorage.removeItem(LEGACY_WALL_TARGETS_KEY);
  } catch {
    // Ignore storage quota or sandbox errors.
  }

  try {
    const raw = window.localStorage.getItem(SCREEN_WALL_STORAGE_KEY);
    if (!raw) {
      return { ...DEFAULT_SCREEN_WALL_CONFIG, items: [] };
    }
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return { ...DEFAULT_SCREEN_WALL_CONFIG, items: [] };
    }
    const rec = parsed as Record<string, unknown>;

    const gridPreset: WallGridPreset = (VALID_GRID_PRESETS as readonly unknown[]).includes(
      rec.gridPreset
    )
      ? (rec.gridPreset as WallGridPreset)
      : DEFAULT_SCREEN_WALL_CONFIG.gridPreset;

    const refreshIntervalMs: WallRefreshIntervalMs = (
      VALID_REFRESH_INTERVALS as readonly unknown[]
    ).includes(rec.refreshIntervalMs)
      ? (rec.refreshIntervalMs as WallRefreshIntervalMs)
      : DEFAULT_SCREEN_WALL_CONFIG.refreshIntervalMs;

    const aspectFit: WallAspectFit = (VALID_ASPECT_FITS as readonly unknown[]).includes(
      rec.aspectFit
    )
      ? (rec.aspectFit as WallAspectFit)
      : DEFAULT_SCREEN_WALL_CONFIG.aspectFit;

    const autoConnectOnline =
      typeof rec.autoConnectOnline === "boolean"
        ? rec.autoConnectOnline
        : DEFAULT_SCREEN_WALL_CONFIG.autoConnectOnline;

    const items: PersistedWallItem[] = [];
    const seenKeys = new Set<string>();

    if (Array.isArray(rec.items)) {
      for (const entry of rec.items) {
        if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
          continue;
        }
        const obj = entry as Record<string, unknown>;
        const hostId = typeof obj.hostId === "string" ? obj.hostId.trim() : "";
        if (!hostId) {
          continue;
        }
        const rawTargetId = typeof obj.targetId === "string" ? obj.targetId.trim() : "";
        const targetId = rawTargetId || "display-0";
        const key = makeWallItemKey(hostId, targetId);
        if (seenKeys.has(key)) {
          continue;
        }
        seenKeys.add(key);

        const label =
          typeof obj.label === "string" && obj.label.trim() ? obj.label.trim() : hostId;
        const platform = typeof obj.platform === "string" ? obj.platform.trim() : "";
        const nodeKind = isValidNodeKind(obj.nodeKind) ? obj.nodeKind : undefined;
        const savedAddr =
          typeof obj.savedAddr === "string" && obj.savedAddr.trim()
            ? obj.savedAddr.trim()
            : null;
        const addedAtMs =
          typeof obj.addedAtMs === "number" && Number.isFinite(obj.addedAtMs) && obj.addedAtMs > 0
            ? obj.addedAtMs
            : Date.now();

        items.push({
          key,
          hostId,
          targetId,
          label,
          platform,
          ...(nodeKind ? { nodeKind } : {}),
          savedAddr,
          addedAtMs,
        });
      }
    }

    return {
      items,
      gridPreset,
      refreshIntervalMs,
      aspectFit,
      autoConnectOnline,
    };
  } catch {
    return { ...DEFAULT_SCREEN_WALL_CONFIG, items: [] };
  }
}

/**
 * Persists `ScreenWallConfig` safely to `localStorage`.
 */
export function saveScreenWallConfig(cfg: ScreenWallConfig): void {
  if (typeof window === "undefined") {
    return;
  }
  try {
    window.localStorage.setItem(SCREEN_WALL_STORAGE_KEY, JSON.stringify(cfg));
  } catch {
    // Ignore storage quota or sandbox errors.
  }
}

/**
 * Checks whether a host (and optional specific target) is currently pinned to the Screen Wall.
 */
export function isDeviceOnScreenWall(
  items: PersistedWallItem[],
  hostId: string,
  targetId?: string | null
): boolean {
  const cleanHostId = hostId.trim();
  if (!cleanHostId || items.length === 0) {
    return false;
  }
  const cleanTargetId = targetId?.trim() ?? "";
  if (!cleanTargetId || cleanTargetId === "primary") {
    return items.some((it) => it.hostId === cleanHostId);
  }
  const exactKey = makeWallItemKey(cleanHostId, cleanTargetId);
  if (
    items.some(
      (it) =>
        it.key === exactKey || (it.hostId === cleanHostId && it.targetId === cleanTargetId)
    )
  ) {
    return true;
  }
  if (isPrimaryDisplayTargetId(cleanTargetId)) {
    return items.some(
      (it) =>
        it.hostId === cleanHostId &&
        (it.targetId === "primary" || it.targetId === "display-0")
    );
  }
  return false;
}

/**
 * Toggles a device/target pin in `ScreenWallConfig`, normalizing placeholder target IDs cleanly.
 */
export function toggleScreenWallItem(
  cfg: ScreenWallConfig,
  input: {
    hostId: string;
    targetId: string;
    label: string;
    platform: string;
    nodeKind?: RemoteNodeKind;
    savedAddr?: string | null;
  }
): { next: ScreenWallConfig; added: boolean } {
  const hostId = input.hostId.trim();
  const targetId = input.targetId.trim() || "display-0";
  const exactKey = makeWallItemKey(hostId, targetId);

  const hasExact = cfg.items.some(
    (it) => it.key === exactKey || (it.hostId === hostId && it.targetId === targetId)
  );
  if (hasExact) {
    const filtered = cfg.items.filter(
      (it) => it.key !== exactKey && !(it.hostId === hostId && it.targetId === targetId)
    );
    return { next: { ...cfg, items: filtered }, added: false };
  }

  if (targetId === "primary") {
    const hasAnyOrPlaceholder = cfg.items.some((it) => it.hostId === hostId);
    if (hasAnyOrPlaceholder) {
      const hasPlaceholder = cfg.items.some(
        (it) =>
          it.hostId === hostId &&
          (it.targetId === "primary" || it.targetId === "display-0")
      );
      const filtered = hasPlaceholder
        ? cfg.items.filter(
            (it) =>
              !(
                it.hostId === hostId &&
                (it.targetId === "primary" || it.targetId === "display-0")
              )
          )
        : cfg.items.filter((it) => it.hostId !== hostId);
      return { next: { ...cfg, items: filtered }, added: false };
    }
  } else if (isPrimaryDisplayTargetId(targetId)) {
    const hasPlaceholder = cfg.items.some(
      (it) =>
        it.hostId === hostId &&
        (it.targetId === "primary" || it.targetId === "display-0")
    );
    if (hasPlaceholder) {
      const filtered = cfg.items.filter(
        (it) =>
          !(
            it.hostId === hostId &&
            (it.targetId === "primary" || it.targetId === "display-0")
          )
      );
      return { next: { ...cfg, items: filtered }, added: false };
    }
  }

  const nextItem: PersistedWallItem = {
    key: exactKey,
    hostId,
    targetId,
    label: input.label.trim() || hostId,
    platform: input.platform.trim(),
    ...(input.nodeKind ? { nodeKind: input.nodeKind } : {}),
    savedAddr: input.savedAddr?.trim() || null,
    addedAtMs: Date.now(),
  };

  return {
    next: {
      ...cfg,
      items: [...cfg.items, nextItem],
    },
    added: true,
  };
}

/**
 * Removes a single pinned tile by its composite `key` without touching any live session.
 */
export function removeScreenWallItem(cfg: ScreenWallConfig, key: string): ScreenWallConfig {
  const nextItems = cfg.items.filter((it) => it.key !== key);
  if (nextItems.length === cfg.items.length) {
    return cfg;
  }
  return {
    ...cfg,
    items: nextItems,
  };
}

/**
 * Reconciles placeholder target IDs (`"primary"` / `"display-0"`) against newly connected host targets.
 * Returns the exact same `cfg` object reference when no reconciliation is required.
 */
export function reconcileConnectedWallTargets(
  cfg: ScreenWallConfig,
  hosts: ConnectedHostView[]
): ScreenWallConfig {
  if (cfg.items.length === 0 || hosts.length === 0) {
    return cfg;
  }

  const connectedById = new Map<string, ConnectedHostView>();
  for (const host of hosts) {
    if (host.connected && host.targets.length > 0) {
      connectedById.set(host.host_id, host);
    }
  }
  if (connectedById.size === 0) {
    return cfg;
  }

  let changed = false;
  const nextItems: PersistedWallItem[] = [];
  const seenKeys = new Set<string>();

  for (const item of cfg.items) {
    const host = connectedById.get(item.hostId);
    if (!host) {
      if (seenKeys.has(item.key)) {
        changed = true;
      } else {
        seenKeys.add(item.key);
        nextItems.push(item);
      }
      continue;
    }

    const exactTarget = host.targets.find((tg) => tg.id === item.targetId);
    if (exactTarget) {
      const isVm =
        exactTarget.capabilities.node_kind === "kuku_vm_instance" ||
        Boolean(exactTarget.capabilities.android?.supports_vm_lifecycle);
      const upgradedLabel = isGenericDisplayName(item.label)
        ? formatHostTargetTitle(
            host.host_name,
            exactTarget.name,
            host.targets.length,
            isVm
          )
        : item.label;
      if (seenKeys.has(item.key)) {
        changed = true;
      } else {
        seenKeys.add(item.key);
        if (upgradedLabel !== item.label) {
          changed = true;
          nextItems.push({ ...item, label: upgradedLabel });
        } else {
          nextItems.push(item);
        }
      }
      continue;
    }

    const shouldReconcileToFirst =
      item.targetId === "primary" ||
      item.targetId === "display-0" ||
      host.targets.length === 1;

    if (shouldReconcileToFirst) {
      const firstTarget = host.targets[0];
      const nextKey = makeWallItemKey(item.hostId, firstTarget.id);
      const isVm =
        firstTarget.capabilities.node_kind === "kuku_vm_instance" ||
        Boolean(firstTarget.capabilities.android?.supports_vm_lifecycle);
      changed = true;
      if (!seenKeys.has(nextKey)) {
        seenKeys.add(nextKey);
        const nextLabel =
          !item.label || item.label === item.hostId || isGenericDisplayName(item.label)
            ? formatHostTargetTitle(
                host.host_name,
                firstTarget.name,
                host.targets.length,
                isVm
              ) || item.hostId
            : item.label;
        nextItems.push({
          ...item,
          key: nextKey,
          targetId: firstTarget.id,
          label: nextLabel,
          platform: item.platform || host.host_platform,
          nodeKind: item.nodeKind ?? firstTarget.capabilities.node_kind,
          savedAddr: item.savedAddr ?? (host.addr || null),
        });
      }
      continue;
    }

    if (seenKeys.has(item.key)) {
      changed = true;
    } else {
      seenKeys.add(item.key);
      nextItems.push(item);
    }
  }

  return changed ? { ...cfg, items: nextItems } : cfg;
}

/**
 * Resolves persisted Screen Wall items into live tile view models across connected hosts,
 * cloud mesh nodes, LAN beacons, and saved bookmarks.
 */
export function resolveScreenWallTiles(params: {
  items: PersistedWallItem[];
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  discovered: DiscoveredPeer[];
  bookmarks: SavedHostBookmark[];
  thumbnails: Record<string, string>;
  connectingHostIds: Set<string>;
}): ResolvedWallTile[] {
  const {
    items,
    hosts,
    cloudNodes,
    discovered,
    bookmarks,
    thumbnails,
    connectingHostIds,
  } = params;

  const hostMap = new Map<string, ConnectedHostView>();
  for (const h of hosts) {
    hostMap.set(h.host_id, h);
  }
  const cloudMap = new Map<string, MeshNodeSummary>();
  for (const n of cloudNodes) {
    cloudMap.set(n.device_id, n);
  }
  const lanMap = new Map<string, DiscoveredPeer>();
  for (const p of discovered) {
    lanMap.set(p.beacon.host_id, p);
  }

  return items.map((item): ResolvedWallTile => {
    const host = hostMap.get(item.hostId) ?? null;
    const cloudNode = cloudMap.get(item.hostId) ?? null;
    const lanPeer = lanMap.get(item.hostId) ?? null;
    const bookmark =
      bookmarks.find(
        (b) =>
          b.host_id === item.hostId ||
          (Boolean(item.savedAddr) && b.addr === item.savedAddr)
      ) ?? null;

    let target: RemoteTargetSummary | null = null;
    let state: WallTileState;

    if (host?.connected) {
      if (host.targets.length > 0) {
        target =
          host.targets.find((tg) => tg.id === item.targetId) ??
          (item.targetId === "primary" ||
          item.targetId === "display-0" ||
          host.targets.length === 1
            ? host.targets[0]
            : null);
      }
      if (target && (target.status === "running" || target.status === "online")) {
        state = "live";
      } else {
        state = "connected_stopped";
      }
    } else {
      if (cloudNode && cloudNode.targets.length > 0) {
        target =
          cloudNode.targets.find((tg) => tg.id === item.targetId) ??
          (item.targetId === "primary" ||
          item.targetId === "display-0" ||
          cloudNode.targets.length === 1
            ? cloudNode.targets[0]
            : null);
      }
      if (connectingHostIds.has(item.hostId)) {
        state = "connecting";
      } else if (Boolean(cloudNode?.online) || lanPeer != null || bookmark != null) {
        state = "ready_unconnected";
      } else {
        state = "offline";
      }
    }

    const effectiveNodeKind =
      target?.capabilities.node_kind ?? cloudNode?.node_kind ?? item.nodeKind;
    const effectivePlatform =
      host?.host_platform ||
      cloudNode?.os_platform ||
      lanPeer?.beacon.platform ||
      item.platform ||
      "";
    const isVm =
      effectiveNodeKind === "kuku_vm_instance" ||
      Boolean(target?.capabilities.android?.supports_vm_lifecycle);
    const platformKind = detectWallPlatformKind(
      effectivePlatform,
      effectiveNodeKind,
      isVm
    );

    const prettyPlatform = formatWallPlatformName(effectivePlatform, platformKind);

    let displayTitle: string;
    if (host && target) {
      displayTitle = formatHostTargetTitle(
        host.host_name,
        target.name,
        host.targets.length,
        isVm
      );
    } else if (cloudNode && target) {
      displayTitle = formatHostTargetTitle(
        cloudNode.display_name,
        target.name,
        cloudNode.targets.length,
        isVm
      );
    } else {
      const fallbackLabel = !isGenericDisplayName(item.label) ? item.label : "";
      displayTitle =
        host?.host_name ||
        cloudNode?.display_name ||
        lanPeer?.beacon.host_name ||
        bookmark?.host_name ||
        fallbackLabel ||
        target?.name ||
        item.hostId;
    }

    const isHeadlessServer =
      effectiveNodeKind === "linux_server" || Boolean(target && target.resolution[0] === 0);

    let subtitle: string;
    if (!isHeadlessServer && target && target.resolution[0] > 0 && target.resolution[1] > 0) {
      subtitle = `${prettyPlatform} · ${target.resolution[0]}×${target.resolution[1]}${
        target.refresh_rate > 0 ? ` · ${target.refresh_rate}Hz` : ""
      }`;
    } else if (isHeadlessServer) {
      subtitle = `${prettyPlatform} · PTY`;
    } else if (lanPeer) {
      subtitle = `${prettyPlatform} · ${lanPeer.addr}`;
    } else if (bookmark?.addr) {
      subtitle = `${prettyPlatform} · ${bookmark.addr}`;
    } else {
      subtitle = prettyPlatform || item.savedAddr || item.hostId.slice(0, 12);
    }

    const isPortrait =
      !isHeadlessServer && target && target.resolution[0] > 0 && target.resolution[1] > 0
        ? target.resolution[1] > target.resolution[0]
        : platformKind === "android" || platformKind === "harmony";

    const requiresPin = Boolean(
      (cloudNode?.requires_pin || lanPeer?.beacon.requires_pin) && !bookmark?.security_pin
    );

    const resolvedTargetId = target?.id ?? item.targetId;
    const thumbnailUrl =
      thumbnails[`${item.hostId}:${resolvedTargetId}`] ??
      thumbnails[`${item.hostId}:${item.targetId}`];

    return {
      item,
      state,
      host,
      target,
      cloudNode,
      lanPeer,
      bookmark,
      displayTitle,
      subtitle,
      platformKind,
      isPortrait,
      isHeadlessServer,
      requiresPin,
      ...(thumbnailUrl ? { thumbnailUrl } : {}),
    };
  });
}

/**
 * Builds a deduplicated, sorted list of candidate devices and displays for the Screen Wall picker.
 */
export function buildWallCandidateDevices(params: {
  items: PersistedWallItem[];
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  discovered: DiscoveredPeer[];
  bookmarks: SavedHostBookmark[];
  excludeHostIds?: ReadonlySet<string>;
}): WallCandidateDevice[] {
  const { items, hosts, cloudNodes, discovered, bookmarks, excludeHostIds } = params;
  const seenHostIds = new Set<string>();
  const seenAddrs = new Set<string>();
  const candidates: WallCandidateDevice[] = [];

  for (const host of hosts) {
    if (excludeHostIds?.has(host.host_id)) {
      continue;
    }
    seenHostIds.add(host.host_id);
    if (host.addr) {
      seenAddrs.add(host.addr);
    }
    if (host.targets.length > 0) {
      for (const tg of host.targets) {
        const isVm =
          tg.capabilities.node_kind === "kuku_vm_instance" ||
          Boolean(tg.capabilities.android?.supports_vm_lifecycle);
        const platformKind = detectWallPlatformKind(
          host.host_platform,
          tg.capabilities.node_kind,
          isVm
        );
        const prettyPlatform = formatWallPlatformName(host.host_platform, platformKind);
        const label = formatHostTargetTitle(
          host.host_name,
          tg.name,
          host.targets.length,
          isVm
        );
        const subtitle =
          tg.resolution[0] > 0 && tg.resolution[1] > 0
            ? `${prettyPlatform} · ${tg.resolution[0]}×${tg.resolution[1]}${
                tg.refresh_rate > 0 ? ` · ${tg.refresh_rate}Hz` : ""
              }`
            : prettyPlatform;

        candidates.push({
          key: makeWallItemKey(host.host_id, tg.id),
          hostId: host.host_id,
          targetId: tg.id,
          label,
          subtitle,
          platform: host.host_platform,
          platformKind,
          nodeKind: tg.capabilities.node_kind,
          savedAddr: host.addr || null,
          online: host.connected,
          connected: host.connected,
          pinned: isDeviceOnScreenWall(items, host.host_id, tg.id),
        });
      }
    } else {
      const platformKind = detectWallPlatformKind(host.host_platform, null, false);
      const prettyPlatform = formatWallPlatformName(host.host_platform, platformKind);
      candidates.push({
        key: makeWallItemKey(host.host_id, "primary"),
        hostId: host.host_id,
        targetId: "primary",
        label: host.host_name,
        subtitle: prettyPlatform,
        platform: host.host_platform,
        platformKind,
        savedAddr: host.addr || null,
        online: host.connected,
        connected: host.connected,
        pinned: isDeviceOnScreenWall(items, host.host_id, "primary"),
      });
    }
  }

  for (const node of cloudNodes) {
    if (
      seenHostIds.has(node.device_id) ||
      excludeHostIds?.has(node.device_id) ||
      node.apk_flavor === "controller"
    ) {
      continue;
    }
    seenHostIds.add(node.device_id);
    for (const lanIp of node.lan_addrs) {
      seenAddrs.add(lanIp);
      if (node.krp_port > 0) {
        seenAddrs.add(`${lanIp}:${node.krp_port}`);
      }
    }
    const primaryLanAddr =
      node.lan_addrs.length > 0 && node.krp_port > 0
        ? `${node.lan_addrs[0]}:${node.krp_port}`
        : null;

    if (node.targets.length > 0) {
      for (const tg of node.targets) {
        const nodeKind = tg.capabilities.node_kind || node.node_kind;
        const isVm =
          nodeKind === "kuku_vm_instance" ||
          Boolean(tg.capabilities.android?.supports_vm_lifecycle);
        const platformKind = detectWallPlatformKind(node.os_platform, nodeKind, isVm);
        const prettyPlatform = formatWallPlatformName(node.os_platform, platformKind);
        const label = formatHostTargetTitle(
          node.display_name,
          tg.name,
          node.targets.length,
          isVm
        );
        const subtitle =
          tg.resolution[0] > 0 && tg.resolution[1] > 0
            ? `${prettyPlatform} · ${tg.resolution[0]}×${tg.resolution[1]}`
            : prettyPlatform;

        candidates.push({
          key: makeWallItemKey(node.device_id, tg.id),
          hostId: node.device_id,
          targetId: tg.id,
          label,
          subtitle,
          platform: node.os_platform,
          platformKind,
          nodeKind,
          savedAddr: primaryLanAddr,
          online: node.online,
          connected: false,
          pinned: isDeviceOnScreenWall(items, node.device_id, tg.id),
        });
      }
    } else {
      const isVm = node.node_kind === "kuku_vm_instance";
      const platformKind = detectWallPlatformKind(node.os_platform, node.node_kind, isVm);
      const prettyPlatform = formatWallPlatformName(node.os_platform, platformKind);
      candidates.push({
        key: makeWallItemKey(node.device_id, "primary"),
        hostId: node.device_id,
        targetId: "primary",
        label: node.display_name,
        subtitle: prettyPlatform,
        platform: node.os_platform,
        platformKind,
        nodeKind: node.node_kind,
        savedAddr: primaryLanAddr,
        online: node.online,
        connected: false,
        pinned: isDeviceOnScreenWall(items, node.device_id, "primary"),
      });
    }
  }

  for (const peer of discovered) {
    if (
      seenHostIds.has(peer.beacon.host_id) ||
      excludeHostIds?.has(peer.beacon.host_id) ||
      seenAddrs.has(peer.addr)
    ) {
      continue;
    }
    seenHostIds.add(peer.beacon.host_id);
    seenAddrs.add(peer.addr);
    const platformKind = detectWallPlatformKind(peer.beacon.platform, null, false);
    const prettyPlatform = formatWallPlatformName(peer.beacon.platform, platformKind);
    candidates.push({
      key: makeWallItemKey(peer.beacon.host_id, "primary"),
      hostId: peer.beacon.host_id,
      targetId: "primary",
      label: peer.beacon.host_name || peer.addr,
      subtitle: `${prettyPlatform} · ${peer.addr}`,
      platform: peer.beacon.platform,
      platformKind,
      savedAddr: peer.addr,
      online: true,
      connected: false,
      pinned: isDeviceOnScreenWall(items, peer.beacon.host_id, "primary"),
    });
  }

  for (const bm of bookmarks) {
    if (
      seenHostIds.has(bm.host_id) ||
      excludeHostIds?.has(bm.host_id) ||
      (bm.addr && seenAddrs.has(bm.addr))
    ) {
      continue;
    }
    seenHostIds.add(bm.host_id);
    if (bm.addr) {
      seenAddrs.add(bm.addr);
    }
    const persistedHint = items.find((it) => it.hostId === bm.host_id);
    const hintPlatform = persistedHint?.platform || "Desktop";
    const platformKind = detectWallPlatformKind(
      hintPlatform,
      persistedHint?.nodeKind ?? null,
      persistedHint?.nodeKind === "kuku_vm_instance"
    );
    const prettyPlatform = formatWallPlatformName(hintPlatform, platformKind);
    candidates.push({
      key: makeWallItemKey(bm.host_id, "primary"),
      hostId: bm.host_id,
      targetId: "primary",
      label: bm.host_name || bm.addr || bm.host_id,
      subtitle: bm.addr ? `${prettyPlatform} · ${bm.addr}` : prettyPlatform,
      platform: persistedHint?.platform || "",
      platformKind,
      ...(persistedHint?.nodeKind ? { nodeKind: persistedHint.nodeKind } : {}),
      savedAddr: bm.addr || null,
      online: false,
      connected: false,
      pinned: isDeviceOnScreenWall(items, bm.host_id, "primary"),
    });
  }

  // Disambiguate identical display names (e.g. multiple Android phones named "KuKu Remote (Android)")
  const labelCounts = new Map<string, number>();
  for (const c of candidates) {
    const norm = c.label.trim().toLowerCase();
    labelCounts.set(norm, (labelCounts.get(norm) ?? 0) + 1);
  }
  for (const c of candidates) {
    if ((labelCounts.get(c.label.trim().toLowerCase()) ?? 0) > 1) {
      const shortId = c.hostId.replace(/[^a-zA-Z0-9]/g, "").slice(-4).toUpperCase();
      if (shortId) {
        c.subtitle = `${c.subtitle} · #${shortId}`;
      }
    }
  }

  candidates.sort((a, b) => {
    const tierA = a.connected ? 0 : a.online ? 1 : 2;
    const tierB = b.connected ? 0 : b.online ? 1 : 2;
    if (tierA !== tierB) {
      return tierA - tierB;
    }
    return a.label.localeCompare(b.label);
  });

  return candidates;
}

/**
 * Computes the active grid column count (`1 | 2 | 3 | 4`) for a given preset and tile count.
 */
export function computeEffectiveGridColumns(
  preset: WallGridPreset,
  tileCount: number
): 1 | 2 | 3 | 4 {
  if (preset === "2x2") return 2;
  if (preset === "3x3") return 3;
  if (preset === "4x4") return 4;
  if (tileCount <= 1) return 1;
  if (tileCount <= 4) return 2;
  if (tileCount <= 9) return 3;
  return 4;
}

/**
 * Computes the adaptive JPEG/WebP thumbnail width budget for the active grid density.
 */
export function computeSnapshotMaxWidth(columns: 1 | 2 | 3 | 4): number {
  if (columns === 1) return 960;
  if (columns === 2) return 640;
  if (columns === 3) return 480;
  return 360;
}

/**
 * Executes an async worker across `items` with bounded concurrency (`>= 1`).
 */
export async function runBoundedPool<T>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T) => Promise<void>
): Promise<void> {
  if (items.length === 0) {
    return;
  }
  const limit = Math.max(1, Math.min(Math.floor(concurrency) || 1, items.length));
  let nextIndex = 0;
  const runners = Array.from({ length: limit }, async () => {
    while (nextIndex < items.length) {
      const current = nextIndex;
      nextIndex += 1;
      await worker(items[current]);
    }
  });
  await Promise.all(runners);
}
