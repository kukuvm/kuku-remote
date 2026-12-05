import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { remoteApi } from "../api/remote";
import type {
  ConnectedHostView,
  DiscoveredPeer,
  MeshNodeSummary,
  RemoteTargetSummary,
  SavedHostBookmark,
} from "../types/remote";
import {
  buildWallCandidateDevices,
  computeEffectiveGridColumns,
  computeSnapshotMaxWidth,
  reconcileConnectedWallTargets,
  removeScreenWallItem,
  resolveScreenWallTiles,
  runBoundedPool,
  toggleScreenWallItem,
  type ResolvedWallTile,
  type ScreenWallConfig,
  type WallAspectFit,
  type WallCandidateDevice,
  type WallGridPreset,
  type WallPlatformKind,
  type WallRefreshIntervalMs,
} from "../utils/screenWallEngine";
import { KukuLogo, OfflineScreenArt, SearchIcon } from "./Icons";

export interface ScreenWallGridViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  config: ScreenWallConfig;
  onChangeConfig: (updater: (prev: ScreenWallConfig) => ScreenWallConfig) => void;
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  discovered: DiscoveredPeer[];
  bookmarks: SavedHostBookmark[];
  thumbnails: Record<string, string>;
  onUpdateThumbnail: (hostId: string, targetId: string, dataUrl: string) => void;
  connectingHostIds: Set<string>;
  selfDeviceIds?: ReadonlySet<string>;
  onOpenDedicatedWindow: (hostId: string, target: RemoteTargetSummary, viewOnly?: boolean) => void;
  onConnectWallTile: (tile: ResolvedWallTile) => void;
  onOpenTerminal: (hostId: string, targetId: string) => void;
  onOpenTransfer: (hostId: string, targetId: string) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "clone" | "blackout_on" | "blackout_off"
  ) => void;
  onShowToast: (msg: string) => void;
}

interface LiveCaptureRefItem {
  hostId: string;
  targetId: string;
}

const GRID_PRESET_OPTIONS: readonly WallGridPreset[] = ["auto", "2x2", "3x3", "4x4"];
const ASPECT_FIT_OPTIONS: readonly WallAspectFit[] = ["contain", "cover"];
const REFRESH_CADENCE_OPTIONS: readonly WallRefreshIntervalMs[] = [1000, 3000, 5000, 0];

function isLanPrivateAddr(addr: string): boolean {
  const host = addr.trim().replace(/^\[/, "").split(":")[0]?.toLowerCase() ?? "";
  if (!host) return false;
  if (
    host === "localhost" ||
    host.startsWith("127.") ||
    host.startsWith("10.") ||
    host.startsWith("192.168.") ||
    host.endsWith(".local")
  ) {
    return true;
  }
  const m172 = /^172\.(\d{1,3})\./.exec(host);
  if (m172) {
    const second = Number(m172[1]);
    return second >= 16 && second <= 31;
  }
  return false;
}

function preloadImageUrl(dataUrl: string): Promise<void> {
  if (typeof Image === "undefined" || !dataUrl) {
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (!settled) {
        settled = true;
        resolve();
      }
    };
    const img = new Image();
    img.onload = finish;
    img.onerror = finish;
    img.src = dataUrl;
    if (typeof img.decode === "function") {
      void img.decode().then(finish, finish);
    }
  });
}

function WallPlatformBadge({
  kind,
  size = 26,
}: {
  kind: WallPlatformKind;
  size?: number;
}) {
  if (kind === "vm") {
    return <KukuLogo size={size} />;
  }
  const iconSz = Math.round(size * 0.58);
  const palette: Record<Exclude<WallPlatformKind, "vm">, { bg: string; fg: string }> = {
    windows: { bg: "rgba(99, 102, 241, 0.14)", fg: "var(--accent)" },
    macos: { bg: "rgba(168, 85, 247, 0.14)", fg: "#a855f7" },
    linux: { bg: "rgba(245, 158, 11, 0.14)", fg: "#f59e0b" },
    android: { bg: "rgba(6, 182, 212, 0.14)", fg: "#06b6d4" },
    harmony: { bg: "rgba(14, 165, 233, 0.14)", fg: "#0ea5e9" },
  };
  const { bg, fg } = palette[kind];

  return (
    <span
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.28),
        background: bg,
        color: fg,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
      aria-hidden="true"
    >
      {kind === "windows" ? (
        <svg width={iconSz} height={iconSz} viewBox="0 0 24 24" fill="currentColor">
          <path d="M3 4.5L10.8 3.4V11.2H3V4.5ZM12 3.2L21 2V11.2H12V3.2ZM3 12.6H10.8V20.4L3 19.3V12.6ZM12 12.6H21V22L12 20.7V12.6Z" />
        </svg>
      ) : kind === "harmony" ? (
        <svg
          width={iconSz}
          height={iconSz}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
        >
          <circle cx="12" cy="10" r="6" />
          <line x1="6.5" y1="19.5" x2="17.5" y2="19.5" />
        </svg>
      ) : kind === "android" ? (
        <svg
          width={iconSz}
          height={iconSz}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="6" y="2.5" width="12" height="19" rx="2.4" />
          <line x1="10" y1="18.5" x2="14" y2="18.5" />
        </svg>
      ) : kind === "linux" ? (
        <svg
          width={iconSz}
          height={iconSz}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.9"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <polyline points="7.5 10 10.5 12.5 7.5 15" />
          <line x1="12.5" y1="15" x2="16.5" y2="15" />
        </svg>
      ) : (
        <svg
          width={iconSz}
          height={iconSz}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.85"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="2.5" y="4" width="19" height="13" rx="2" />
          <line x1="8" y1="20" x2="16" y2="20" />
          <line x1="12" y1="17" x2="12" y2="20" />
        </svg>
      )}
    </span>
  );
}

export function ScreenWallGridView(props: ScreenWallGridViewProps) {
  const {
    t,
    config,
    onChangeConfig,
    hosts,
    cloudNodes,
    discovered,
    bookmarks,
    thumbnails,
    onUpdateThumbnail,
    connectingHostIds,
    selfDeviceIds,
    onOpenDedicatedWindow,
    onConnectWallTile,
    onOpenTerminal,
    onOpenTransfer,
    onControlTarget,
    onShowToast,
  } = props;

  const [pickerOpen, setPickerOpen] = useState(false);
  const [pickerQuery, setPickerQuery] = useState("");
  const [lastSnapAtMs, setLastSnapAtMs] = useState<Record<string, number>>({});
  const [refreshingKeys, setRefreshingKeys] = useState<Set<string>>(() => new Set());
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const [docHidden, setDocHidden] = useState<boolean>(() =>
    typeof document !== "undefined" ? document.hidden : false
  );

  const mountedRef = useRef(true);
  const inFlightSnapRef = useRef<Set<string>>(new Set());
  const sweepActiveRef = useRef(false);
  const autoAttemptedRef = useRef<Set<string>>(new Set());
  const prevAutoConnectRef = useRef<boolean>(config.autoConnectOnline);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Reconcile placeholder target IDs when hosts connect with enumerated targets.
  useEffect(() => {
    onChangeConfig((prev) => reconcileConnectedWallTargets(prev, hosts));
  }, [hosts, onChangeConfig]);

  const tiles = useMemo(
    () =>
      resolveScreenWallTiles({
        items: config.items,
        hosts,
        cloudNodes,
        discovered,
        bookmarks,
        thumbnails,
        connectingHostIds,
      }),
    [
      config.items,
      hosts,
      cloudNodes,
      discovered,
      bookmarks,
      thumbnails,
      connectingHostIds,
    ]
  );

  const effectiveCols = useMemo(
    () => computeEffectiveGridColumns(config.gridPreset, tiles.length),
    [config.gridPreset, tiles.length]
  );
  const snapshotMaxWidth = useMemo(
    () => computeSnapshotMaxWidth(effectiveCols),
    [effectiveCols]
  );

  const liveScreenTargets = useMemo<LiveCaptureRefItem[]>(() => {
    const seen = new Set<string>();
    const list: LiveCaptureRefItem[] = [];
    for (const tl of tiles) {
      if (tl.state === "live" && !tl.isHeadlessServer && tl.host && tl.target) {
        const k = `${tl.host.host_id}:${tl.target.id}`;
        if (!seen.has(k)) {
          seen.add(k);
          list.push({ hostId: tl.host.host_id, targetId: tl.target.id });
        }
      }
    }
    return list;
  }, [tiles]);

  const liveTargetSig = useMemo(
    () => liveScreenTargets.map((it) => `${it.hostId}:${it.targetId}`).join("|"),
    [liveScreenTargets]
  );

  const liveTargetsRef = useRef<LiveCaptureRefItem[]>(liveScreenTargets);
  liveTargetsRef.current = liveScreenTargets;
  const maxWidthRef = useRef<number>(snapshotMaxWidth);
  maxWidthRef.current = snapshotMaxWidth;

  const captureSingleTarget = useCallback(
    async (hostId: string, targetId: string, maxWidth: number) => {
      const snapKey = `${hostId}:${targetId}`;
      if (inFlightSnapRef.current.has(snapKey)) {
        return;
      }
      inFlightSnapRef.current.add(snapKey);
      if (mountedRef.current) {
        setRefreshingKeys((prev) => {
          const next = new Set(prev);
          next.add(snapKey);
          return next;
        });
      }
      try {
        const dataUrl = await remoteApi.captureTargetThumbnail(hostId, targetId, maxWidth);
        if (dataUrl && dataUrl.trim().length > 0) {
          await preloadImageUrl(dataUrl);
          if (mountedRef.current) {
            const ts = Date.now();
            onUpdateThumbnail(hostId, targetId, dataUrl);
            setLastSnapAtMs((prev) => ({ ...prev, [snapKey]: ts }));
            setNowMs(ts);
          }
        }
      } catch {
        // Transient capture timeouts or disconnected sockets are safely ignored per tick.
      } finally {
        inFlightSnapRef.current.delete(snapKey);
        if (mountedRef.current) {
          setRefreshingKeys((prev) => {
            if (!prev.has(snapKey)) return prev;
            const next = new Set(prev);
            next.delete(snapKey);
            return next;
          });
        }
      }
    },
    [onUpdateThumbnail]
  );

  const sweepLiveTiles = useCallback(async () => {
    if (sweepActiveRef.current) {
      return;
    }
    const targets = liveTargetsRef.current;
    if (targets.length === 0) {
      return;
    }
    const widthBudget = maxWidthRef.current;
    sweepActiveRef.current = true;
    try {
      await runBoundedPool(targets, 4, async (entry) => {
        await captureSingleTarget(entry.hostId, entry.targetId, widthBudget);
      });
    } finally {
      sweepActiveRef.current = false;
    }
  }, [captureSingleTarget]);

  // Pause snapshot polling when window/tab is hidden; resume immediately when visible.
  useEffect(() => {
    if (typeof document === "undefined") {
      return;
    }
    const handleVisibility = () => {
      const hidden = document.hidden;
      setDocHidden(hidden);
      if (!hidden) {
        setNowMs(Date.now());
        void sweepLiveTiles();
      }
    };
    document.addEventListener("visibilitychange", handleVisibility);
    return () => document.removeEventListener("visibilitychange", handleVisibility);
  }, [sweepLiveTiles]);

  // Immediate snapshot pass when live targets appear or grid width budget changes.
  useEffect(() => {
    if (!docHidden && liveTargetSig.length > 0) {
      void sweepLiveTiles();
    }
  }, [docHidden, liveTargetSig, snapshotMaxWidth, sweepLiveTiles]);

  // Steady background polling cadence (`1000 | 3000 | 5000`, paused when `0` or hidden).
  useEffect(() => {
    if (config.refreshIntervalMs === 0 || docHidden || liveTargetSig.length === 0) {
      return;
    }
    const timer = window.setInterval(() => {
      void sweepLiveTiles();
    }, config.refreshIntervalMs);
    return () => window.clearInterval(timer);
  }, [config.refreshIntervalMs, docHidden, liveTargetSig, sweepLiveTiles]);

  // Lightweight 1s clock ticker for telemetry freshness labels while live tiles are visible.
  useEffect(() => {
    if (docHidden || liveTargetSig.length === 0) {
      return;
    }
    const timer = window.setInterval(() => {
      setNowMs(Date.now());
    }, 1000);
    return () => window.clearInterval(timer);
  }, [docHidden, liveTargetSig]);

  // Auto-connect online standby devices once per session without infinite retry loops.
  useEffect(() => {
    if (!prevAutoConnectRef.current && config.autoConnectOnline) {
      autoAttemptedRef.current.clear();
    }
    prevAutoConnectRef.current = config.autoConnectOnline;

    if (!config.autoConnectOnline) {
      return;
    }
    for (const tile of tiles) {
      const hostId = tile.item.hostId;
      if (
        tile.state === "ready_unconnected" &&
        !tile.requiresPin &&
        !connectingHostIds.has(hostId) &&
        !autoAttemptedRef.current.has(hostId)
      ) {
        autoAttemptedRef.current.add(hostId);
        onConnectWallTile(tile);
      }
    }
  }, [config.autoConnectOnline, tiles, connectingHostIds, onConnectWallTile]);

  // Close Device Picker modal on Escape key.
  useEffect(() => {
    if (!pickerOpen) {
      return;
    }
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        setPickerOpen(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [pickerOpen]);

  const liveCount = useMemo(
    () => tiles.filter((tl) => tl.state === "live").length,
    [tiles]
  );
  const readyStatCount = useMemo(
    () =>
      tiles.filter(
        (tl) =>
          tl.state === "ready_unconnected" ||
          tl.state === "connecting" ||
          tl.state === "connected_stopped"
      ).length,
    [tiles]
  );
  const offlineCount = useMemo(
    () => tiles.filter((tl) => tl.state === "offline").length,
    [tiles]
  );

  const readyTiles = useMemo(() => {
    const seenHosts = new Set<string>();
    const unique: ResolvedWallTile[] = [];
    for (const tl of tiles) {
      if (tl.state === "ready_unconnected" && !seenHosts.has(tl.item.hostId)) {
        seenHosts.add(tl.item.hostId);
        unique.push(tl);
      }
    }
    return unique;
  }, [tiles]);

  const amoledLiveTiles = useMemo(
    () =>
      tiles.filter(
        (tl) =>
          tl.state === "live" &&
          tl.host != null &&
          tl.target != null &&
          Boolean(tl.target.capabilities.android?.supports_amoled_blackout_keepawake)
      ),
    [tiles]
  );

  const candidates = useMemo(
    () =>
      buildWallCandidateDevices({
        items: config.items,
        hosts,
        cloudNodes,
        discovered,
        bookmarks,
        excludeHostIds: selfDeviceIds,
      }),
    [config.items, hosts, cloudNodes, discovered, bookmarks, selfDeviceIds]
  );

  const filteredCandidates = useMemo(() => {
    const q = pickerQuery.trim().toLowerCase();
    if (!q) {
      return candidates;
    }
    return candidates.filter(
      (c) =>
        c.label.toLowerCase().includes(q) ||
        c.subtitle.toLowerCase().includes(q) ||
        c.platform.toLowerCase().includes(q) ||
        c.hostId.toLowerCase().includes(q)
    );
  }, [candidates, pickerQuery]);

  const unpinnedOnlineCandidates = useMemo(
    () => candidates.filter((c) => (c.connected || c.online) && !c.pinned),
    [candidates]
  );

  const handleManualConnectTile = useCallback(
    (tile: ResolvedWallTile) => {
      autoAttemptedRef.current.delete(tile.item.hostId);
      autoAttemptedRef.current.add(tile.item.hostId);
      onConnectWallTile(tile);
    },
    [onConnectWallTile]
  );

  const handleConnectAllReady = useCallback(() => {
    if (readyTiles.length === 0) {
      return;
    }
    for (const tile of readyTiles) {
      autoAttemptedRef.current.delete(tile.item.hostId);
      autoAttemptedRef.current.add(tile.item.hostId);
      onConnectWallTile(tile);
    }
    onShowToast(t("wall.batchConnectedToast", { count: readyTiles.length }));
  }, [readyTiles, onConnectWallTile, onShowToast, t]);

  const handleBatchAmoled = useCallback(
    (mode: "blackout_on" | "blackout_off") => {
      if (amoledLiveTiles.length === 0) {
        return;
      }
      for (const tl of amoledLiveTiles) {
        if (tl.host && tl.target) {
          onControlTarget(tl.host.host_id, tl.target.id, mode);
        }
      }
      onShowToast(
        t(mode === "blackout_on" ? "wall.batchBlackoutToast" : "wall.batchWakeToast", {
          count: amoledLiveTiles.length,
        })
      );
    },
    [amoledLiveTiles, onControlTarget, onShowToast, t]
  );

  const handleToggleCandidate = useCallback(
    (cand: WallCandidateDevice) => {
      const willAdd = !cand.pinned;
      onChangeConfig((prev) => {
        const res = toggleScreenWallItem(prev, {
          hostId: cand.hostId,
          targetId: cand.targetId,
          label: cand.label,
          platform: cand.platform,
          nodeKind: cand.nodeKind,
          savedAddr: cand.savedAddr,
        });
        return res.next;
      });
      onShowToast(
        t(willAdd ? "wall.addedToast" : "wall.removedToast", { name: cand.label })
      );
    },
    [onChangeConfig, onShowToast, t]
  );

  const handlePinAllOnline = useCallback(() => {
    if (unpinnedOnlineCandidates.length === 0) {
      return;
    }
    const countToAdd = unpinnedOnlineCandidates.length;
    const firstLabel = unpinnedOnlineCandidates[0]?.label ?? "";
    onChangeConfig((prev) => {
      let cur = prev;
      for (const cand of unpinnedOnlineCandidates) {
        const res = toggleScreenWallItem(cur, {
          hostId: cand.hostId,
          targetId: cand.targetId,
          label: cand.label,
          platform: cand.platform,
          nodeKind: cand.nodeKind,
          savedAddr: cand.savedAddr,
        });
        cur = res.next;
      }
      return cur;
    });
    onShowToast(
      t("wall.addedToast", {
        name: countToAdd === 1 ? firstLabel : `${countToAdd}`,
      })
    );
  }, [unpinnedOnlineCandidates, onChangeConfig, onShowToast, t]);

  const presetLabel = (preset: WallGridPreset): string => {
    if (preset === "2x2") return t("wall.layout2x2");
    if (preset === "3x3") return t("wall.layout3x3");
    if (preset === "4x4") return t("wall.layout4x4");
    return t("wall.layoutAuto");
  };

  const refreshCadenceLabel = (ms: WallRefreshIntervalMs): string => {
    if (ms === 1000) return t("wall.refresh1s");
    if (ms === 3000) return t("wall.refresh3s");
    if (ms === 5000) return t("wall.refresh5s");
    return t("wall.refreshPaused");
  };

  const formatTransportBadge = (host: ConnectedHostView): string => {
    let label: string;
    if (host.transport_kind === "direct_p2p") {
      label = isLanPrivateAddr(host.addr) ? "LAN" : t("hosts.pathDirectP2p");
    } else if (host.transport_kind === "self_hosted_relay") {
      label = t("hosts.pathSelfHosted");
    } else {
      label = t("hosts.pathOfficialRelay");
    }
    if (host.rtt_ms > 0) {
      return `${label} · ${Math.round(host.rtt_ms)}ms`;
    }
    return label;
  };

  const resolveTransportTone = (
    host: ConnectedHostView
  ): "tone-lan" | "tone-p2p" | "tone-relay" => {
    if (host.transport_kind === "direct_p2p") {
      return isLanPrivateAddr(host.addr) ? "tone-lan" : "tone-p2p";
    }
    return "tone-relay";
  };

  return (
    <div className="kr-wall-root">
      {/* Command Matrix Header */}
      <header className="kr-wall-header">
        <div className="kr-wall-header-left">
          <div className="kr-wall-title-group">
            <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 10 }}>
              <h2 className="kr-wall-title">{t("wall.title")}</h2>
              <div className="kr-wall-stat-pills">
                <span className="kr-wall-stat-pill is-live">
                  {t("wall.badgeLive", { count: liveCount })}
                </span>
                <span className="kr-wall-stat-pill is-ready">
                  {t("wall.badgeReady", { count: readyStatCount })}
                </span>
                <span className="kr-wall-stat-pill is-offline">
                  {t("wall.badgeOffline", { count: offlineCount })}
                </span>
              </div>
            </div>
            <p className="kr-wall-subtitle">{t("wall.subtitle")}</p>
          </div>
        </div>

        <div className="kr-wall-toolbar">
          {/* Layout Preset Segmented Control */}
          <div className="kr-wall-seg" role="group">
            {GRID_PRESET_OPTIONS.map((preset) => (
              <button
                key={preset}
                type="button"
                className={`kr-wall-seg-btn${config.gridPreset === preset ? " active" : ""}`}
                onClick={() =>
                  onChangeConfig((prev) =>
                    prev.gridPreset === preset ? prev : { ...prev, gridPreset: preset }
                  )
                }
              >
                {presetLabel(preset)}
              </button>
            ))}
          </div>

          {/* Aspect Fit Segmented Control */}
          <div className="kr-wall-seg" role="group">
            {ASPECT_FIT_OPTIONS.map((fit) => (
              <button
                key={fit}
                type="button"
                className={`kr-wall-seg-btn${config.aspectFit === fit ? " active" : ""}`}
                title={fit === "contain" ? t("wall.fitContainHint") : t("wall.fitCoverHint")}
                onClick={() =>
                  onChangeConfig((prev) =>
                    prev.aspectFit === fit ? prev : { ...prev, aspectFit: fit }
                  )
                }
              >
                {fit === "contain" ? t("wall.fitContain") : t("wall.fitCover")}
              </button>
            ))}
          </div>

          <span className="kr-wall-divider" aria-hidden="true" />

          {/* Snapshot Refresh Cadence + Manual Sweep */}
          <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <div className="kr-wall-seg" role="group">
              {REFRESH_CADENCE_OPTIONS.map((ms) => (
                <button
                  key={ms}
                  type="button"
                  className={`kr-wall-seg-btn${
                    config.refreshIntervalMs === ms ? " active" : ""
                  }`}
                  onClick={() =>
                    onChangeConfig((prev) =>
                      prev.refreshIntervalMs === ms
                        ? prev
                        : { ...prev, refreshIntervalMs: ms }
                    )
                  }
                >
                  {refreshCadenceLabel(ms)}
                </button>
              ))}
            </div>

            <button
              type="button"
              className="kr-btn"
              disabled={liveScreenTargets.length === 0 || refreshingKeys.size > 0}
              onClick={() => void sweepLiveTiles()}
              title={t("wall.refreshNowBtn")}
            >
              <svg
                width="13"
                height="13"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="2"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                <polyline points="21 3 21 9 15 9" />
              </svg>
              <span>{t("wall.refreshNowBtn")}</span>
            </button>
          </div>

          <span className="kr-wall-divider" aria-hidden="true" />

          {/* Auto-Connect Standby Toggle */}
          <button
            type="button"
            className={`kr-btn${config.autoConnectOnline ? " active" : ""}`}
            aria-pressed={config.autoConnectOnline}
            title={t("wall.autoConnectHint")}
            onClick={() =>
              onChangeConfig((prev) => ({
                ...prev,
                autoConnectOnline: !prev.autoConnectOnline,
              }))
            }
          >
            <svg
              width="13"
              height="13"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2" />
            </svg>
            <span>{t("wall.autoConnectToggle")}</span>
          </button>

          {/* Conditional Batch Actions */}
          {readyTiles.length > 0 && (
            <button
              type="button"
              className="kr-btn primary"
              onClick={handleConnectAllReady}
            >
              <span>{t("wall.connectAllBtn", { count: readyTiles.length })}</span>
            </button>
          )}

          {amoledLiveTiles.length > 0 && (
            <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              <button
                type="button"
                className="kr-btn"
                onClick={() => handleBatchAmoled("blackout_on")}
              >
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.95"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                </svg>
                <span>{t("wall.batchBlackoutBtn")}</span>
              </button>
              <button
                type="button"
                className="kr-btn"
                onClick={() => handleBatchAmoled("blackout_off")}
              >
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.95"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <circle cx="12" cy="12" r="4" />
                  <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                </svg>
                <span>{t("wall.batchWakeBtn")}</span>
              </button>
            </div>
          )}

          {/* + Manage Wall Picker Button */}
          <button
            type="button"
            className={`kr-btn${readyTiles.length === 0 ? " primary" : ""}`}
            onClick={() => setPickerOpen(true)}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <line x1="12" y1="5" x2="12" y2="19" />
              <line x1="5" y1="12" x2="19" y2="12" />
            </svg>
            <span>{t("wall.addDevicesBtn")}</span>
          </button>
        </div>
      </header>

      {/* Empty Blueprint State vs Monitor Tile Matrix */}
      <div className="kr-wall-body kr-scroll">
        {tiles.length === 0 ? (
          <div className="kr-wall-empty">
          <div className="kr-wall-empty-blueprint" aria-hidden="true">
            {[0, 1, 2, 3].map((slotIdx) => (
              <div key={slotIdx} className="kr-wall-empty-cell">
                {slotIdx === 0 ? (
                  <svg
                    width="28"
                    height="28"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <rect x="2.5" y="4" width="19" height="13" rx="2" />
                    <line x1="8" y1="20" x2="16" y2="20" />
                    <line x1="12" y1="17" x2="12" y2="20" />
                  </svg>
                ) : slotIdx === 1 ? (
                  <svg
                    width="26"
                    height="26"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <rect x="6" y="2.5" width="12" height="19" rx="2.4" />
                    <line x1="10" y1="18.5" x2="14" y2="18.5" />
                  </svg>
                ) : slotIdx === 2 ? (
                  <svg
                    width="26"
                    height="26"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <rect x="3" y="4" width="18" height="16" rx="2.5" />
                    <polyline points="7.5 10 10.5 12.5 7.5 15" />
                    <line x1="12.5" y1="15" x2="16.5" y2="15" />
                  </svg>
                ) : (
                  <svg
                    width="26"
                    height="26"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.6"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <line x1="12" y1="6" x2="12" y2="18" />
                    <line x1="6" y1="12" x2="18" y2="12" />
                  </svg>
                )}
              </div>
            ))}
          </div>
          <h3
            style={{
              margin: "6px 0 0",
              fontSize: 16,
              fontWeight: 700,
              color: "var(--text-strong)",
            }}
          >
            {t("wall.emptyTitle")}
          </h3>
          <p
            style={{
              margin: 0,
              maxWidth: 460,
              fontSize: 13,
              lineHeight: 1.6,
              color: "var(--text-secondary)",
              textAlign: "center",
            }}
          >
            {t("wall.emptyDesc")}
          </p>
          <button
            type="button"
            className="kr-btn primary"
            style={{ marginTop: 6, height: 36, padding: "0 18px" }}
            onClick={() => setPickerOpen(true)}
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
              aria-hidden="true"
            >
              <line x1="12" y1="5" x2="12" y2="19" />
              <line x1="5" y1="12" x2="19" y2="12" />
            </svg>
            <span>{t("wall.emptyAddBtn")}</span>
          </button>
        </div>
      ) : (
        <div
          className={`kr-wall-grid cols-${effectiveCols}`}
          data-cols={effectiveCols}
        >
          {tiles.map((tile) => {
            const stateModifier =
              tile.state === "live"
                ? "is-live"
                : tile.state === "ready_unconnected"
                ? "is-ready"
                : tile.state === "connecting"
                ? "is-connecting"
                : tile.state === "connected_stopped"
                ? "is-stopped"
                : "is-offline";

            const resolvedTargetId = tile.target?.id ?? tile.item.targetId;
            const snapKey = `${tile.item.hostId}:${resolvedTargetId}`;
            const snapTs = lastSnapAtMs[snapKey];
            const isTileRefreshing = refreshingKeys.has(snapKey);
            const ageSec =
              snapTs != null ? Math.max(0, Math.floor((nowMs - snapTs) / 1000)) : null;

            const isDesktopPlatform =
              tile.platformKind === "windows" ||
              tile.platformKind === "macos" ||
              tile.platformKind === "linux";
            const supportsTerminal =
              isDesktopPlatform ||
              tile.isHeadlessServer ||
              Boolean(tile.target?.capabilities.terminal);
            const supportsVmLifecycle = Boolean(
              tile.target?.capabilities.android?.supports_vm_lifecycle
            );
            const supportsAmoledBlackout = Boolean(
              tile.target?.capabilities.android?.supports_amoled_blackout_keepawake
            );
            const batteryPct = tile.target?.battery_percent;

            let freshnessText: string;
            if (tile.state === "live") {
              if (tile.isHeadlessServer) {
                freshnessText = t("wall.stateHeadless");
              } else if (ageSec != null) {
                freshnessText =
                  ageSec < 4
                    ? t("wall.updatedJustNow")
                    : t("wall.updatedSecsAgo", { sec: ageSec });
              } else {
                freshnessText = t("wall.stateLive");
              }
            } else if (tile.state === "connected_stopped") {
              freshnessText = t("wall.stateStopped");
            } else if (tile.state === "connecting") {
              freshnessText = t("wall.stateConnecting");
            } else if (tile.state === "ready_unconnected") {
              freshnessText = t("wall.stateReady");
            } else {
              freshnessText = t("wall.stateOffline");
            }

            return (
              <article
                key={tile.item.key}
                className={`kr-wall-tile ${stateModifier}${
                  tile.isPortrait ? " is-portrait" : ""
                }`}
              >
                {/* Top Monitor Bezel */}
                <div className="kr-wall-tile-head">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 9,
                      minWidth: 0,
                      flex: 1,
                    }}
                  >
                    <WallPlatformBadge kind={tile.platformKind} size={28} />
                    <div className="kr-wall-tile-title-wrap">
                      <div className="kr-wall-tile-title" title={tile.displayTitle}>
                        {tile.displayTitle}
                      </div>
                      <div className="kr-wall-tile-meta" title={tile.subtitle}>
                        {tile.subtitle}
                      </div>
                    </div>
                  </div>

                  <div className="kr-wall-tile-badges">
                    {tile.state === "live" && tile.host && (
                      <span className={`kr-wall-pill ${resolveTransportTone(tile.host)}`}>
                        {formatTransportBadge(tile.host)}
                      </span>
                    )}

                    <span
                      className={`kr-wall-pill ${
                        tile.state === "live"
                          ? "tone-live"
                          : tile.state === "ready_unconnected" ||
                            tile.state === "connecting"
                          ? "tone-warn"
                          : "tone-muted"
                      }`}
                    >
                      {tile.state === "live" && <span className="kr-wall-live-dot" />}
                      <span>{freshnessText}</span>
                    </span>

                    {tile.state === "ready_unconnected" && tile.requiresPin && (
                      <span className="kr-wall-pill tone-p2p">
                        {t("hosts.pinNeededBadge")}
                      </span>
                    )}

                    {batteryPct != null && (
                      <span className="kr-wall-pill tone-muted">
                        <svg
                          width="11"
                          height="11"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="2"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          aria-hidden="true"
                        >
                          <rect x="2" y="7" width="18" height="10" rx="2" />
                          <line x1="22" y1="11" x2="22" y2="13" />
                        </svg>
                        <span>{t("hosts.batteryBadge", { pct: batteryPct })}</span>
                      </span>
                    )}
                  </div>
                </div>

                {/* Monitor Screen Stage */}
                <div
                  className={`kr-wall-tile-stage ${
                    config.aspectFit === "cover" ? "fit-cover" : "fit-contain"
                  }`}
                  onDoubleClick={() => {
                    if (tile.state === "live" && tile.host && tile.target) {
                      if (tile.isHeadlessServer) {
                        onOpenTerminal(tile.host.host_id, tile.target.id);
                      } else {
                        onOpenDedicatedWindow(tile.host.host_id, tile.target, false);
                      }
                    }
                  }}
                >
                  {tile.thumbnailUrl && !tile.isHeadlessServer && (
                    <img
                      className="kr-wall-tile-img"
                      src={tile.thumbnailUrl}
                      alt={tile.displayTitle}
                      draggable={false}
                      style={{
                        opacity: tile.state === "live" ? 1 : 0.24,
                        filter: tile.state === "live" ? "none" : "grayscale(0.35)",
                      }}
                    />
                  )}

                  {/* Live Headless PTY Server Stage */}
                  {tile.state === "live" &&
                    tile.isHeadlessServer &&
                    tile.host &&
                    tile.target && (
                      <div className="kr-wall-tile-placeholder">
                        <svg
                          width="30"
                          height="30"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          style={{ color: "#22d3ee" }}
                          aria-hidden="true"
                        >
                          <polyline points="4 17 10 11 4 5" />
                          <line x1="12" y1="19" x2="20" y2="19" />
                        </svg>
                        <span>{t("wall.headlessTileHint")}</span>
                        <button
                          type="button"
                          className="kr-btn primary"
                          onClick={() =>
                            onOpenTerminal(tile.host!.host_id, tile.target!.id)
                          }
                        >
                          <span>{t("wall.openTerminalBtn")}</span>
                        </button>
                      </div>
                    )}

                  {/* Live Graphical Screen Waiting First Frame + Hover CTA */}
                  {tile.state === "live" &&
                    !tile.isHeadlessServer &&
                    tile.host &&
                    tile.target && (
                      <>
                        {!tile.thumbnailUrl && (
                          <div className="kr-wall-tile-placeholder">
                            <span>{t("wall.waitingFirstSnap")}</span>
                          </div>
                        )}
                        <div className="kr-wall-tile-hover-cta">
                          <button
                            type="button"
                            className="kr-btn primary"
                            onClick={() =>
                              onOpenDedicatedWindow(
                                tile.host!.host_id,
                                tile.target!,
                                false
                              )
                            }
                          >
                            {t("wall.openWindowBtn")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() =>
                              onOpenDedicatedWindow(
                                tile.host!.host_id,
                                tile.target!,
                                true
                              )
                            }
                          >
                            {t("wall.viewOnlyBtn")}
                          </button>
                        </div>
                      </>
                    )}

                  {/* Connected but Powered-Off VM Stage */}
                  {tile.state === "connected_stopped" && (
                    <div className="kr-wall-tile-placeholder">
                      <OfflineScreenArt size={38} />
                      <span>{t("wall.stateStopped")}</span>
                      {tile.host && tile.target && supportsVmLifecycle && (
                        <button
                          type="button"
                          className="kr-btn primary"
                          onClick={() =>
                            onControlTarget(
                              tile.host!.host_id,
                              tile.target!.id,
                              "start"
                            )
                          }
                        >
                          {t("wall.bootVmBtn")}
                        </button>
                      )}
                    </div>
                  )}

                  {/* Connecting Handshake Stage */}
                  {tile.state === "connecting" && (
                    <div className="kr-wall-tile-placeholder">
                      <svg
                        width="26"
                        height="26"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2.2"
                        strokeLinecap="round"
                        style={{ color: "#818cf8" }}
                        aria-hidden="true"
                      >
                        <path d="M12 2a10 10 0 0 1 10 10">
                          <animateTransform
                            attributeName="transform"
                            type="rotate"
                            from="0 12 12"
                            to="360 12 12"
                            dur="0.85s"
                            repeatCount="indefinite"
                          />
                        </path>
                      </svg>
                      <span>{t("wall.stateConnecting")}</span>
                    </div>
                  )}

                  {/* Ready Standby Unconnected Stage */}
                  {tile.state === "ready_unconnected" && (
                    <div className="kr-wall-tile-placeholder">
                      <span>{t("wall.standbyTileHint")}</span>
                      <button
                        type="button"
                        className="kr-btn primary"
                        onClick={() => handleManualConnectTile(tile)}
                      >
                        {t("wall.connectTileBtn")}
                      </button>
                      {tile.requiresPin && (
                        <span style={{ fontSize: 11 }}>{t("wall.connectWithPinHint")}</span>
                      )}
                    </div>
                  )}

                  {/* Offline Stage */}
                  {tile.state === "offline" && (
                    <div className="kr-wall-tile-placeholder">
                      <OfflineScreenArt size={38} />
                      <span>{t("wall.offlineTileHint")}</span>
                    </div>
                  )}
                </div>

                {/* Footer Quick Action Strip */}
                <div className="kr-wall-tile-foot">
                  <div className="kr-wall-foot-left">
                    {supportsTerminal && (
                      <button
                        type="button"
                        className="kr-wall-icon-btn"
                        disabled={tile.state !== "live" || !tile.host || !tile.target}
                        title={t("wall.openTerminalBtn")}
                        aria-label={t("wall.openTerminalBtn")}
                        onClick={() => {
                          if (tile.host && tile.target) {
                            onOpenTerminal(tile.host.host_id, tile.target.id);
                          }
                        }}
                      >
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.95"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          aria-hidden="true"
                        >
                          <polyline points="4 17 10 11 4 5" />
                          <line x1="12" y1="19" x2="20" y2="19" />
                        </svg>
                        <span>{t("wall.openTerminalBtn")}</span>
                      </button>
                    )}

                    {tile.state === "live" && tile.host && tile.target && (
                      <button
                        type="button"
                        className="kr-wall-icon-btn"
                        title={t("wall.openTransferBtn")}
                        aria-label={t("wall.openTransferBtn")}
                        onClick={() =>
                          onOpenTransfer(tile.host!.host_id, tile.target!.id)
                        }
                      >
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.9"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          aria-hidden="true"
                        >
                          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
                        </svg>
                        <span>{t("wall.openTransferBtn")}</span>
                      </button>
                    )}

                    {supportsVmLifecycle && tile.host && tile.target && (
                      <button
                        type="button"
                        className="kr-wall-icon-btn"
                        title={
                          tile.state === "live"
                            ? t("wall.stopVmBtn")
                            : t("wall.bootVmBtn")
                        }
                        aria-label={
                          tile.state === "live"
                            ? t("wall.stopVmBtn")
                            : t("wall.bootVmBtn")
                        }
                        onClick={() =>
                          onControlTarget(
                            tile.host!.host_id,
                            tile.target!.id,
                            tile.state === "live" ? "stop" : "start"
                          )
                        }
                      >
                        <svg
                          width="14"
                          height="14"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.95"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          aria-hidden="true"
                        >
                          <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
                          <line x1="12" y1="2" x2="12" y2="12" />
                        </svg>
                        <span>
                          {tile.state === "live"
                            ? t("wall.stopVmBtn")
                            : t("wall.bootVmBtn")}
                        </span>
                      </button>
                    )}

                    {supportsAmoledBlackout &&
                      tile.state === "live" &&
                      tile.host &&
                      tile.target && (
                        <>
                          <button
                            type="button"
                            className="kr-wall-icon-btn"
                            title={t("wall.blackoutBtn")}
                            aria-label={t("wall.blackoutBtn")}
                            onClick={() =>
                              onControlTarget(
                                tile.host!.host_id,
                                tile.target!.id,
                                "blackout_on"
                              )
                            }
                          >
                            <svg
                              width="14"
                              height="14"
                              viewBox="0 0 24 24"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.95"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                            </svg>
                            <span>{t("wall.blackoutBtn")}</span>
                          </button>

                          <button
                            type="button"
                            className="kr-wall-icon-btn"
                            title={t("wall.wakeBtn")}
                            aria-label={t("wall.wakeBtn")}
                            onClick={() =>
                              onControlTarget(
                                tile.host!.host_id,
                                tile.target!.id,
                                "blackout_off"
                              )
                            }
                          >
                            <svg
                              width="14"
                              height="14"
                              viewBox="0 0 24 24"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth="1.95"
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              aria-hidden="true"
                            >
                              <circle cx="12" cy="12" r="4" />
                              <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41" />
                            </svg>
                            <span>{t("wall.wakeBtn")}</span>
                          </button>
                        </>
                      )}

                    {tile.state === "live" &&
                      !tile.isHeadlessServer &&
                      tile.host &&
                      tile.target && (
                        <button
                          type="button"
                          className="kr-wall-icon-btn"
                          disabled={isTileRefreshing}
                          title={t("wall.refreshTileBtn")}
                          aria-label={t("wall.refreshTileBtn")}
                          onClick={() =>
                            void captureSingleTarget(
                              tile.host!.host_id,
                              tile.target!.id,
                              snapshotMaxWidth
                            )
                          }
                        >
                          <svg
                            width="14"
                            height="14"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="2"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                            aria-hidden="true"
                          >
                            <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                            <polyline points="21 3 21 9 15 9" />
                          </svg>
                        </button>
                      )}
                  </div>

                  <div className="kr-wall-foot-right">
                    <button
                      type="button"
                      className="kr-wall-icon-btn danger"
                      title={t("wall.removeTileBtn")}
                      aria-label={t("wall.removeTileBtn")}
                      onClick={() => {
                        onChangeConfig((prev) =>
                          removeScreenWallItem(prev, tile.item.key)
                        );
                        onShowToast(
                          t("wall.removedToast", { name: tile.displayTitle })
                        );
                      }}
                    >
                      <svg
                        width="14"
                        height="14"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="2"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                        aria-hidden="true"
                      >
                        <line x1="18" y1="6" x2="6" y2="18" />
                        <line x1="6" y1="6" x2="18" y2="18" />
                      </svg>
                    </button>
                  </div>
                </div>
              </article>
            );
          })}
        </div>
        )}
      </div>

      {/* Device Picker Modal */}
      {pickerOpen && (
        <div
          className="kr-wall-modal-backdrop"
          onClick={(ev) => {
            if (ev.target === ev.currentTarget) {
              setPickerOpen(false);
            }
          }}
        >
          <div
            className="kr-wall-modal"
            role="dialog"
            aria-modal="true"
            aria-label={t("wall.pickerTitle")}
          >
            {/* Modal Header */}
            <div className="kr-wall-modal-head">
              <div style={{ minWidth: 0 }}>
                <h3 className="kr-wall-modal-title">{t("wall.pickerTitle")}</h3>
                <div className="kr-wall-modal-sub">
                  {t("wall.pickerSubtitle", { count: config.items.length })}
                </div>
              </div>

              <button
                type="button"
                className="kr-wall-modal-close"
                aria-label={t("wall.pickerDoneBtn")}
                onClick={() => setPickerOpen(false)}
              >
                <svg
                  width="15"
                  height="15"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.1"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <line x1="18" y1="6" x2="6" y2="18" />
                  <line x1="6" y1="6" x2="18" y2="18" />
                </svg>
              </button>
            </div>

            {/* Search & Batch Pin Bar */}
            <div className="kr-wall-modal-search">
              <div className="kr-wall-search-box">
                <span className="kr-wall-search-icon" aria-hidden="true">
                  <SearchIcon size={15} />
                </span>
                <input
                  className="kr-input kr-wall-search-input"
                  value={pickerQuery}
                  onChange={(ev) => setPickerQuery(ev.target.value)}
                  placeholder={t("wall.pickerSearchPlaceholder")}
                />
              </div>

              <button
                type="button"
                className="kr-btn kr-wall-batch-pin-btn"
                disabled={unpinnedOnlineCandidates.length === 0}
                onClick={handlePinAllOnline}
              >
                {t("wall.pickerSelectAllOnline")}
              </button>
            </div>

            {/* Scrollable Candidate List */}
            <div className="kr-wall-modal-list">
              {filteredCandidates.length === 0 ? (
                <div className="kr-wall-modal-empty">
                  {t("wall.pickerNoDevices")}
                </div>
              ) : (
                filteredCandidates.map((cand) => {
                  const statusTone = cand.connected
                    ? "is-connected"
                    : cand.online
                    ? "is-online"
                    : "is-offline";
                  const statusLabel = cand.connected || cand.online
                    ? t("proHome.statusOnline")
                    : t("proHome.statusOffline");
                  return (
                    <div
                      key={cand.key}
                      className={`kr-wall-picker-row${cand.pinned ? " is-pinned" : ""}`}
                      onClick={() => handleToggleCandidate(cand)}
                    >
                      <div className="kr-wall-picker-main">
                        <WallPlatformBadge kind={cand.platformKind} size={36} />
                        <div className="kr-wall-picker-info">
                          <div className="kr-wall-picker-title-row">
                            <span className="kr-wall-picker-name">{cand.label}</span>
                            <span className={`kr-wall-picker-status ${statusTone}`}>
                              <span className="kr-wall-picker-status-dot" />
                              <span>{statusLabel}</span>
                            </span>
                          </div>
                          <div className="kr-wall-picker-sub">{cand.subtitle}</div>
                        </div>
                      </div>

                      <button
                        type="button"
                        className={`kr-btn kr-wall-pin-btn${cand.pinned ? " active" : ""}`}
                        onClick={(ev) => {
                          ev.stopPropagation();
                          handleToggleCandidate(cand);
                        }}
                      >
                        {cand.pinned
                          ? t("wall.pickerPinnedBadge")
                          : t("wall.pickerPinBtn")}
                      </button>
                    </div>
                  );
                })
              )}
            </div>

            {/* Modal Footer */}
            <div className="kr-wall-modal-foot">
              <button
                type="button"
                className="kr-btn danger kr-wall-foot-btn"
                disabled={config.items.length === 0}
                onClick={() =>
                  onChangeConfig((prev) =>
                    prev.items.length === 0 ? prev : { ...prev, items: [] }
                  )
                }
              >
                {t("wall.clearAllBtn")}
              </button>

              <button
                type="button"
                className="kr-btn primary kr-wall-foot-btn is-done"
                onClick={() => setPickerOpen(false)}
              >
                {t("wall.pickerDoneBtn")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
