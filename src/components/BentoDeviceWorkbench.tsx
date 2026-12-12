import { useEffect, useMemo, useRef, useState } from "react";
import { remoteApi } from "../api/remote";
import type {
  ConnectedHostView,
  MeshNodeSummary,
  PublicChangelogEntry,
  RemoteAppEntry,
  RemoteNodeKind,
  RemoteSystemTelemetry,
  RemoteTargetSummary,
} from "../types/remote";
import {
  formatBytesHuman,
  formatRateBytesPerSec,
  formatRelativeOfflineAgo,
  type DeviceUserMetaMap,
} from "../utils/deviceMetadata";
import { KukuLogo, WirelessSecondDisplayIcon } from "./Icons";
import {
  formatCleanPeerAddr,
  isHostOnLan,
  resolveHostTransportSummary,
} from "../utils/lanTransport";
import {
  isDesktopTargetSecondDisplayEligible,
  isMeshNodeSecondDisplayEligible,
} from "./WirelessSecondDisplayModal";

export type WorkbenchPlatformKind =
  | "windows"
  | "macos"
  | "linux"
  | "android"
  | "ios"
  | "harmony"
  | "web"
  | "vm";

export type WorkbenchDeviceItem =
  | {
      key: string;
      deviceId: string;
      group: "my" | "vm";
      kind: "connected";
      host: ConnectedHostView;
      target: RemoteTargetSummary;
      platformKind: WorkbenchPlatformKind;
      rawTitle: string;
      displayTitle: string;
      remark?: string;
      favorite: boolean;
      online: boolean;
      controlledBySelf: boolean;
      lastSeenMs?: number;
    }
  | {
      key: string;
      deviceId: string;
      group: "my" | "vm";
      kind: "cloud";
      node: MeshNodeSummary;
      target: RemoteTargetSummary | null;
      platformKind: WorkbenchPlatformKind;
      rawTitle: string;
      displayTitle: string;
      remark?: string;
      favorite: boolean;
      online: boolean;
      hostDisabled: boolean;
      lastSeenMs?: number;
    };

export function WorkbenchPlatformTile({
  kind,
  size = 36,
}: {
  kind: WorkbenchPlatformKind;
  size?: number;
}) {
  const iconSz = Math.round(size * 0.54);
  if (kind === "vm") {
    return <KukuLogo size={size} />;
  }

  const palette: Record<
    Exclude<WorkbenchPlatformKind, "vm">,
    { bg: string; fg: string; solidBg?: string }
  > = {
    windows: { bg: "rgba(37, 99, 235, 0.13)", fg: "#2563eb", solidBg: "#2563eb" },
    macos: { bg: "rgba(15, 23, 42, 0.08)", fg: "var(--text-strong)" },
    ios: { bg: "rgba(37, 99, 235, 0.11)", fg: "#2563eb" },
    android: { bg: "rgba(22, 163, 74, 0.12)", fg: "#16a34a" },
    harmony: { bg: "rgba(2, 132, 199, 0.12)", fg: "#0284c7" },
    linux: { bg: "rgba(13, 148, 136, 0.12)", fg: "#0d9488" },
    web: { bg: "rgba(14, 165, 233, 0.12)", fg: "#0284c7" },
  };

  const p = palette[kind];
  const isHeroWindows = kind === "windows" && size >= 44;

  return (
    <div
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.25),
        background: isHeroWindows ? p.solidBg : p.bg,
        color: isHeroWindows ? "#ffffff" : p.fg,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      {kind === "windows" ? (
        <svg width={iconSz} height={iconSz} viewBox="0 0 24 24" fill="currentColor">
          <path d="M3 4.5L10.8 3.4V11.2H3V4.5ZM12 3.2L21 2V11.2H12V3.2ZM3 12.6H10.8V20.4L3 19.3V12.6ZM12 12.6H21V22L12 20.7V12.6Z" />
        </svg>
      ) : kind === "ios" || kind === "macos" ? (
        <svg width={iconSz} height={iconSz} viewBox="0 0 24 24" fill="currentColor">
          <path d="M16.36 12.76c-.02-2.17 1.77-3.22 1.85-3.27-1.01-1.48-2.58-1.68-3.13-1.7-1.33-.14-2.61.79-3.29.79-.68 0-1.72-.77-2.84-.75-1.46.02-2.81.85-3.56 2.16-1.52 2.64-.39 6.54 1.09 8.68.72 1.05 1.58 2.22 2.71 2.18 1.09-.04 1.5-.7 2.82-.7 1.31 0 1.69.7 2.84.68 1.18-.02 1.92-1.06 2.63-2.11.83-1.21 1.17-2.39 1.19-2.45-.03-.01-2.29-.88-2.31-3.51zM14.2 6.38c.6-.73 1.01-1.74.89-2.75-.87.04-1.93.58-2.55 1.3-.55.64-1.04 1.67-.91 2.66.97.08 1.97-.49 2.57-1.21z" />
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
          strokeWidth="1.85"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <polyline points="7 10 10 12.5 7 15" />
          <line x1="12.5" y1="15" x2="17" y2="15" />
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
    </div>
  );
}

/**
 * Safely saves a `data:image/png;base64,...` screenshot to local disk without 0-byte WebKit/Firefox
 * revocation races (`blob-download-anchor-revoke` standard: append to `document.body` -> click -> 2s delayed revoke).
 */
function downloadDataUrlScreenshot(dataUrl: string, fileName: string): boolean {
  if (typeof document === "undefined" || !dataUrl.startsWith("data:image/")) return false;
  try {
    const commaIdx = dataUrl.indexOf(",");
    if (commaIdx < 0) return false;
    const b64 = dataUrl.slice(commaIdx + 1);
    const bin = window.atob(b64);
    if (bin.length === 0) return false;
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      bytes[i] = bin.charCodeAt(i);
    }
    const blob = new Blob([bytes], { type: "image/png" });
    const blobUrl = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = blobUrl;
    anchor.download = fileName;
    anchor.style.display = "none";
    document.body.appendChild(anchor);
    anchor.click();
    window.setTimeout(() => {
      anchor.remove();
      URL.revokeObjectURL(blobUrl);
    }, 2000);
    return true;
  } catch {
    return false;
  }
}

const telemetryMemoryCache = new Map<string, RemoteSystemTelemetry>();

export interface BentoDeviceHomeViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  language: string;
  displayVersion: string;
  selectedItem: WorkbenchDeviceItem;
  allItems: WorkbenchDeviceItem[];
  deviceMetaMap: DeviceUserMetaMap;
  thumbnails: Record<string, string>;
  onWall: boolean;
  connecting: boolean;
  nowMs: number;
  remoteApps: RemoteAppEntry[];
  loadingApps: boolean;
  apkInstalling: boolean;
  onSelectDevice: (itemKey: string) => void;
  onJumpToDeviceManager: () => void;
  onPrimaryEnter: (item: WorkbenchDeviceItem, viewOnly?: boolean) => void;
  onEnterDisplayTarget: (item: WorkbenchDeviceItem, target: RemoteTargetSummary) => void;
  onToggleWallPin: () => void;
  onOpenTransfer: (item: WorkbenchDeviceItem) => void;
  onOpenTerminal: (item: WorkbenchDeviceItem) => void;
  onRefreshDevice: (item: WorkbenchDeviceItem) => void;
  onDisconnectHost: (hostId: string) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "clone" | "blackout_on" | "blackout_off"
  ) => void;
  onInstallApkQuick: () => void;
  onLaunchAndroidApp: (hostId: string, target: RemoteTargetSummary, pkg: string) => void;
  onOpenWirelessSecondDisplay?: (preferredHostId?: string) => void;
  onSetDeviceRemark: (deviceId: string, remark: string) => void;
  onToggleDeviceFavorite: (deviceId: string) => void;
  onOpenChangelogModal: () => void;
  onOpenFaqFeedbackModal: () => void;
  onShowToast: (msg: string) => void;
  onStartControlWithRecording?: (item: WorkbenchDeviceItem) => void;
}

export function BentoDeviceHomeView(props: BentoDeviceHomeViewProps) {
  const {
    t,
    language,
    displayVersion,
    selectedItem,
    allItems,
    thumbnails,
    onWall,
    connecting,
    nowMs,
    remoteApps,
    loadingApps,
    apkInstalling,
    onSelectDevice,
    onJumpToDeviceManager,
    onPrimaryEnter,
    onEnterDisplayTarget,
    onToggleWallPin,
    onOpenTransfer,
    onOpenTerminal,
    onRefreshDevice,
    onDisconnectHost,
    onControlTarget,
    onInstallApkQuick,
    onLaunchAndroidApp,
    onOpenWirelessSecondDisplay,
    onSetDeviceRemark,
    onToggleDeviceFavorite,
    onOpenChangelogModal,
    onOpenFaqFeedbackModal,
    onShowToast,
    onStartControlWithRecording,
  } = props;

  const [telemetry, setTelemetry] = useState<RemoteSystemTelemetry | null>(
    () => telemetryMemoryCache.get(selectedItem.deviceId) ?? null
  );
  const [telemetryLoading, setTelemetryLoading] = useState(false);
  const [selectedMonitorIdx, setSelectedMonitorIdx] = useState(0);
  const [remarkModalOpen, setRemarkModalOpen] = useState(false);
  const [remarkDraft, setRemarkDraft] = useState(selectedItem.remark ?? "");
  const [powerConfirmAction, setPowerConfirmAction] = useState<"reboot" | "shutdown" | null>(null);
  const [powerBusy, setPowerBusy] = useState(false);
  const [quickBusyLabel, setQuickBusyLabel] = useState<string | null>(null);
  const [guideModalOpen, setGuideModalOpen] = useState(false);
  const [maskIp, setMaskIp] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [latestChangelog, setLatestChangelog] = useState<PublicChangelogEntry | null>(null);
  const moreMenuRef = useRef<HTMLDivElement | null>(null);
  const quickSendFileRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    setSelectedMonitorIdx(0);
    setTelemetry(telemetryMemoryCache.get(selectedItem.deviceId) ?? null);
    setRemarkDraft(selectedItem.remark ?? "");
    setMoreMenuOpen(false);
  }, [selectedItem.deviceId, selectedItem.remark]);

  useEffect(() => {
    let cancelled = false;
    void remoteApi
      .fetchAppChangelogs()
      .then((list) => {
        if (!cancelled && Array.isArray(list) && list.length > 0) {
          setLatestChangelog(list[0]);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!moreMenuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (moreMenuRef.current && !moreMenuRef.current.contains(e.target as Node)) {
        setMoreMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    return () => window.removeEventListener("mousedown", onDown);
  }, [moreMenuOpen]);

  // Low-overhead 3s on-demand telemetry polling ONLY while connected & visible on Home
  useEffect(() => {
    if (selectedItem.kind !== "connected" || !selectedItem.online) {
      return;
    }
    const hostId = selectedItem.host.host_id;
    const targetId = selectedItem.target.id;
    const devId = selectedItem.deviceId;
    let cancelled = false;

    const sampleOnce = async (isPeriodic = false) => {
      if (
        typeof document !== "undefined" &&
        (document.hidden ||
          document.visibilityState === "hidden" ||
          (isPeriodic && !document.hasFocus()))
      ) {
        return;
      }
      try {
        const res = await remoteApi.getRemoteSystemTelemetry(hostId, targetId);
        if (!cancelled && res) {
          telemetryMemoryCache.set(devId, res);
          setTelemetry(res);
        }
      } catch {
        // Legacy/mobile host without system telemetry: silently keep null
      }
    };

    void sampleOnce(false);
    const timer = window.setInterval(() => {
      void sampleOnce(true);
    }, 3000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [
    selectedItem.deviceId,
    selectedItem.kind,
    selectedItem.online,
    selectedItem.kind === "connected" ? selectedItem.host.host_id : "",
    selectedItem.kind === "connected" ? selectedItem.target.id : "",
  ]);

  const displays = useMemo<RemoteTargetSummary[]>(() => {
    if (selectedItem.kind === "connected") {
      return selectedItem.host.targets.length > 0
        ? selectedItem.host.targets
        : [selectedItem.target];
    }
    if (selectedItem.node.targets.length > 0) {
      return selectedItem.node.targets;
    }
    const fallbackKind: RemoteNodeKind = selectedItem.node.node_kind || "windows_desktop";
    return [
      {
        id: "display-0",
        name: selectedItem.displayTitle,
        status: selectedItem.online ? "online" : "stopped",
        resolution: [1920, 1080],
        refresh_rate: 60,
        android_api: null,
        capabilities: {
          node_kind: fallbackKind,
          media: {
            codecs: ["h264"],
            supports_yuv444: false,
            supports_audio_capture: false,
            max_refresh_rate: 60,
          },
          input: {
            multitouch_slots: 0,
            hid_keyboard: true,
            gamepad: false,
            relative_mouse: true,
            cursor_shape_sync: true,
          },
          transfer: {
            clipboard_sync: true,
            chunked_file_transfer: true,
          },
          android: null,
          desktop: null,
        },
      },
    ];
  }, [selectedItem]);

  const activeDisplay = displays[Math.min(selectedMonitorIdx, displays.length - 1)] ?? displays[0];
  const resTuple = activeDisplay?.resolution ?? [1920, 1080];
  const fpsVal = activeDisplay?.refresh_rate ?? 60;
  const isHeadless =
    (selectedItem.kind === "connected" &&
      (selectedItem.target.capabilities.node_kind === "linux_server" || resTuple[0] === 0)) ||
    (selectedItem.kind === "cloud" && selectedItem.node.node_kind === "linux_server");
  const isVm = selectedItem.platformKind === "vm";
  const isAndroidOrVm =
    selectedItem.platformKind === "android" || selectedItem.platformKind === "vm";
  const isDesktop =
    selectedItem.platformKind === "windows" ||
    selectedItem.platformKind === "macos" ||
    selectedItem.platformKind === "linux" ||
    selectedItem.platformKind === "harmony";

  const osBaseLabel =
    telemetry?.os_name ||
    (selectedItem.kind === "connected"
      ? selectedItem.host.host_platform
      : selectedItem.node.os_platform);

  const rawIpAddr = useMemo(() => {
    if (selectedItem.kind === "connected") {
      const addr = selectedItem.host.addr || "";
      const clean = formatCleanPeerAddr(addr);
      if (
        clean &&
        !addr.toLowerCase().includes("/v1/relay") &&
        !addr.toLowerCase().includes("/v1/self-relay") &&
        !clean.includes("kukuvm.com") &&
        !clean.startsWith("relay")
      ) {
        return clean.startsWith("[")
          ? clean.slice(1, clean.indexOf("]") > 1 ? clean.indexOf("]") : undefined)
          : clean.split(":")[0] || clean;
      }
      return selectedItem.host.transport_kind === "direct_p2p"
        ? isHostOnLan(selectedItem.host)
          ? t("hosts.pathLanDirect")
          : t("hosts.pathDirectP2p")
        : selectedItem.host.transport_kind === "self_hosted_relay"
        ? t("hosts.pathSelfHosted")
        : t("hosts.pathOfficialRelay");
    }
    return selectedItem.node.lan_addrs[0] || selectedItem.node.wan_addrs?.[0] || "Cloud Mesh";
  }, [selectedItem, t]);

  const displayIpAddr = useMemo(() => {
    if (!maskIp) return rawIpAddr;
    if (/^\d+\.\d+\.\d+\.\d+$/.test(rawIpAddr)) {
      const parts = rawIpAddr.split(".");
      return `${parts[0]}.${parts[1]}.*.*`;
    }
    return "•••.•••.•••";
  }, [maskIp, rawIpAddr]);

  const thumbUrl =
    selectedItem.kind === "connected"
      ? thumbnails[`${selectedItem.host.host_id}:${activeDisplay.id}`] ??
        thumbnails[`${selectedItem.host.host_id}:${selectedItem.target.id}`]
      : undefined;

  const offlineAgoText = !selectedItem.online
    ? formatRelativeOfflineAgo(selectedItem.lastSeenMs, nowMs, t)
    : "";

  const supportsTerminal =
    isDesktop ||
    isHeadless ||
    (selectedItem.kind === "connected" && Boolean(selectedItem.target.capabilities.terminal));

  const supportsSecondDisplay =
    isDesktop &&
    Boolean(onOpenWirelessSecondDisplay) &&
    (selectedItem.kind === "connected"
      ? isDesktopTargetSecondDisplayEligible(selectedItem.target)
      : isMeshNodeSecondDisplayEligible(selectedItem.node));

  const supportsPowerControl =
    selectedItem.kind === "connected"
      ? Boolean(selectedItem.target.capabilities.desktop?.supports_power_control)
      : isDesktop;

  // Favorite & Recently Used Devices (Top 3 excluding currently selected if >1 device exists)
  const favoriteCards = useMemo(() => {
    const others = allItems.filter((i) => i.key !== selectedItem.key);
    const pool = others.length > 0 ? others : allItems;
    const starred = pool.filter((i) => i.favorite);
    if (starred.length >= 3) return starred.slice(0, 3);
    const unstarred = pool
      .filter((i) => !i.favorite)
      .sort((a, b) => Number(b.online) - Number(a.online));
    return [...starred, ...unstarred].slice(0, 3);
  }, [allItems, selectedItem.key]);

  // Helper: ensure connected host (auto-connects cloud node on demand!)
  const ensureConnectedHostAndTarget = async (): Promise<{
    hostId: string;
    targetId: string;
  } | null> => {
    if (selectedItem.kind === "connected") {
      return {
        hostId: selectedItem.host.host_id,
        targetId: activeDisplay?.id ?? selectedItem.target.id,
      };
    }
    if (!selectedItem.online || selectedItem.hostDisabled) {
      onShowToast(t("bento.deviceOfflineHint"));
      return null;
    }
    try {
      setTelemetryLoading(true);
      const connected = await remoteApi.connectCloudRelayNode(selectedItem.node.device_id);
      onRefreshDevice(selectedItem);
      const firstTg = connected.targets[0]?.id ?? activeDisplay?.id ?? "display-0";
      return { hostId: connected.host_id, targetId: firstTg };
    } catch (e) {
      onShowToast(String(e));
      return null;
    } finally {
      setTelemetryLoading(false);
    }
  };

  const handleQuickScreenshot = async () => {
    if (quickBusyLabel) return;
    setQuickBusyLabel("screenshot");
    try {
      const conn = await ensureConnectedHostAndTarget();
      if (!conn) return;
      const pngDataUrl = await remoteApi.captureTargetThumbnail(conn.hostId, conn.targetId, 1920);
      const safeName = selectedItem.displayTitle.replace(/[^a-zA-Z0-9\u4e00-\u9fa5_-]+/g, "_");
      const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
      const saved = downloadDataUrlScreenshot(pngDataUrl, `KuKu_${safeName}_${stamp}.png`);
      if (saved) {
        onShowToast(t("bento.screenshotSavedToast"));
      } else {
        onShowToast(t("bento.screenshotFailedToast"));
      }
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setQuickBusyLabel(null);
    }
  };

  const handleQuickLockScreen = async () => {
    if (quickBusyLabel) return;
    setQuickBusyLabel("lock");
    try {
      const conn = await ensureConnectedHostAndTarget();
      if (!conn) return;
      await remoteApi.sendRemoteKeyCombo(conn.hostId, conn.targetId, "lock_screen");
      onShowToast(t("bento.lockScreenSentToast"));
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setQuickBusyLabel(null);
    }
  };

  const handleQuickSendFilePicked = async (file: File) => {
    setQuickBusyLabel("send_file");
    try {
      const conn = await ensureConnectedHostAndTarget();
      if (!conn) return;
      onShowToast(t("bento.sendingFileToast", { name: file.name }));
      const stagedPath = await remoteApi.stageLocalPackageFile(file);
      const outcome = await remoteApi.pushLocalFileToRemote(
        conn.hostId,
        conn.targetId,
        stagedPath,
        null
      );
      onShowToast(
        t("bento.sentFileDoneToast", {
          name: file.name,
          detail: outcome.detail || "",
        })
      );
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setQuickBusyLabel(null);
    }
  };

  const handleConfirmPowerControl = async () => {
    if (!powerConfirmAction || powerBusy) return;
    setPowerBusy(true);
    try {
      const conn = await ensureConnectedHostAndTarget();
      if (!conn) return;
      const msg = await remoteApi.hostPowerControl(
        conn.hostId,
        conn.targetId,
        powerConfirmAction
      );
      onShowToast(msg || t("bento.powerCommandSentToast"));
      setPowerConfirmAction(null);
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setPowerBusy(false);
    }
  };

  const handleProbeTelemetryNow = async () => {
    if (telemetryLoading) return;
    const conn = await ensureConnectedHostAndTarget();
    if (!conn) return;
    setTelemetryLoading(true);
    try {
      const snap = await remoteApi.getRemoteSystemTelemetry(conn.hostId, conn.targetId);
      telemetryMemoryCache.set(selectedItem.deviceId, snap);
      setTelemetry(snap);
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setTelemetryLoading(false);
    }
  };

  const cpuPct = telemetry ? Math.round(Math.max(0, Math.min(100, telemetry.cpu_usage_pct))) : null;
  const memPct =
    telemetry && telemetry.mem_total_bytes > 0
      ? Math.round(
          Math.max(0, Math.min(100, (telemetry.mem_used_bytes / telemetry.mem_total_bytes) * 100))
        )
      : null;
  const diskUsedBytes =
    telemetry && telemetry.disk_total_bytes > 0
      ? Math.max(0, telemetry.disk_total_bytes - telemetry.disk_free_bytes)
      : 0;
  const diskPct =
    telemetry && telemetry.disk_total_bytes > 0
      ? Math.round(Math.max(0, Math.min(100, (diskUsedBytes / telemetry.disk_total_bytes) * 100)))
      : null;

  const changelogSubText = latestChangelog
    ? `v${latestChangelog.version} ${
        language.startsWith("zh")
          ? latestChangelog.title_zh || latestChangelog.title_en
          : latestChangelog.title_en || latestChangelog.title_zh
      }`
    : `v${displayVersion} ${t("bento.changelogDefaultSub")}`;

  return (
    <div className="kr-bento-canvas">
      <input
        ref={quickSendFileRef}
        type="file"
        style={{ display: "none" }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (f) void handleQuickSendFilePicked(f);
        }}
      />

      {/* ROW 1: Device Hero & Primary Action Strip */}
      <section className="kr-bento-hero">
        <div className="kr-bento-hero-top">
          <div style={{ display: "flex", alignItems: "center", gap: 15, minWidth: 0 }}>
            <WorkbenchPlatformTile kind={selectedItem.platformKind} size={50} />
            <div style={{ minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 9, flexWrap: "wrap" }}>
                <span
                  style={{
                    fontSize: 19,
                    fontWeight: 700,
                    color: "var(--text-strong)",
                    letterSpacing: "-0.01em",
                  }}
                >
                  {selectedItem.displayTitle}
                </span>
                {selectedItem.remark && (
                  <span
                    style={{
                      fontSize: 12,
                      color: "var(--text-muted)",
                      fontWeight: 500,
                    }}
                  >
                    ({selectedItem.rawTitle})
                  </span>
                )}
                <span
                  className={`kr-pro-hero-pill ${selectedItem.online ? "online" : "offline"}`}
                >
                  <span
                    style={{
                      width: 6,
                      height: 6,
                      borderRadius: 999,
                      background: "currentColor",
                      display: "inline-block",
                      marginRight: 5,
                    }}
                  />
                  {selectedItem.online
                    ? t("proHome.statusOnline")
                    : offlineAgoText
                    ? `${t("proHome.statusOffline")} · ${offlineAgoText}`
                    : t("proHome.statusOffline")}
                </span>
                {selectedItem.kind === "connected" && (() => {
                  const chip = resolveHostTransportSummary(t, selectedItem.host, {
                    compact: false,
                    includeRtt: false,
                  });
                  return (
                    <span className={`kr-pro-transport-chip ${chip.tone}`}>
                      {chip.label}
                    </span>
                  );
                })()}
              </div>

              <div className="kr-bento-specs-line">
                <span>{osBaseLabel}</span>
                {!isHeadless && (
                  <>
                    <span className="kr-bento-specs-sep">|</span>
                    <span>
                      {resTuple[0]} × {resTuple[1]}
                    </span>
                    <span className="kr-bento-specs-sep">|</span>
                    <span>{fpsVal}Hz</span>
                  </>
                )}
                <span className="kr-bento-specs-sep">|</span>
                <span
                  style={{ cursor: "pointer" }}
                  title={t("bento.toggleIpMaskTitle")}
                  onClick={() => setMaskIp((v) => !v)}
                >
                  IP: {displayIpAddr}
                </span>
                {selectedItem.kind === "connected" && selectedItem.host.rtt_ms > 0 && (
                  <>
                    <span className="kr-bento-specs-sep">|</span>
                    <span style={{ color: "var(--online-text)" }}>
                      {selectedItem.host.rtt_ms} ms
                    </span>
                  </>
                )}
              </div>
            </div>
          </div>

          <div className="kr-bento-hero-meta-actions">
            <button
              type="button"
              className="kr-bento-ghost-btn"
              onClick={() => {
                setRemarkDraft(selectedItem.remark ?? "");
                setRemarkModalOpen(true);
              }}
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <path d="M12 20h9" />
                <path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z" />
              </svg>
              <span>{t("bento.remarkBtn")}</span>
            </button>

            <button
              type="button"
              className={`kr-bento-ghost-btn${selectedItem.favorite ? " starred" : ""}`}
              onClick={() => onToggleDeviceFavorite(selectedItem.deviceId)}
            >
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill={selectedItem.favorite ? "currentColor" : "none"}
                stroke="currentColor"
                strokeWidth="1.9"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" />
              </svg>
              <span>
                {selectedItem.favorite ? t("bento.favoritedBtn") : t("bento.setFavoriteBtn")}
              </span>
            </button>

            <div ref={moreMenuRef} style={{ position: "relative" }}>
              <button
                type="button"
                className="kr-bento-ghost-btn"
                style={{ padding: "0 7px" }}
                onClick={() => setMoreMenuOpen((v) => !v)}
              >
                <svg width="15" height="15" viewBox="0 0 24 24" fill="currentColor">
                  <circle cx="12" cy="5" r="1.8" />
                  <circle cx="12" cy="12" r="1.8" />
                  <circle cx="12" cy="19" r="1.8" />
                </svg>
              </button>
              {moreMenuOpen && (
                <div
                  className="kr-pro-dropdown"
                  style={{ right: 0, top: 34, minWidth: 184, zIndex: 55 }}
                >
                  <button
                    type="button"
                    className="kr-pro-dropdown-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      void navigator.clipboard?.writeText(rawIpAddr).catch(() => {});
                      onShowToast(t("proHome.assistCopiedToast"));
                    }}
                  >
                    {t("bento.copyDeviceAddr")}
                  </button>
                  {supportsSecondDisplay && onOpenWirelessSecondDisplay && (
                    <button
                      type="button"
                      className="kr-pro-dropdown-item"
                      onClick={() => {
                        setMoreMenuOpen(false);
                        onOpenWirelessSecondDisplay(selectedItem.deviceId);
                      }}
                    >
                      {t("secondDisplay.shortBtn")}
                    </button>
                  )}
                  {selectedItem.kind === "connected" && (
                    <button
                      type="button"
                      className="kr-pro-dropdown-item danger"
                      onClick={() => {
                        setMoreMenuOpen(false);
                        onDisconnectHost(selectedItem.host.host_id);
                      }}
                    >
                      {t("proHome.moreDisconnect")}
                    </button>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>

        {/* Action Strip */}
        <div className="kr-bento-action-strip">
          <button
            type="button"
            className="kr-bento-cta-primary"
            disabled={
              (!selectedItem.online && !isVm) ||
              (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
              connecting
            }
            onClick={() => onPrimaryEnter(selectedItem, false)}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <rect x="2" y="3" width="20" height="14" rx="2" />
              <line x1="8" y1="21" x2="16" y2="21" />
              <line x1="12" y1="17" x2="12" y2="21" />
            </svg>
            <span>
              {isVm && !selectedItem.online
                ? t("proHome.bootVmBtn")
                : isHeadless
                ? t("terminal.enterTerminalBtn")
                : isDesktop
                ? t("proHome.enterDesktopBtn")
                : t("proHome.enterPhoneBtn")}
            </span>
          </button>

          {!isHeadless && (
            <button
              type="button"
              className="kr-bento-action-pill"
              disabled={
                !selectedItem.online ||
                (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
                connecting
              }
              onClick={() => onPrimaryEnter(selectedItem, false)}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <rect x="7" y="2" width="10" height="20" rx="5" />
                <line x1="12" y1="6" x2="12" y2="10" />
              </svg>
              <span>{t("bento.remoteControlBtn")}</span>
            </button>
          )}

          <button
            type="button"
            className="kr-bento-action-pill"
            disabled={!selectedItem.online || connecting}
            onClick={() => onOpenTransfer(selectedItem)}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
            </svg>
            <span>{t("proHome.toolFileTransfer")}</span>
          </button>

          {!isHeadless && (
            <button
              type="button"
              className="kr-bento-action-pill"
              disabled={
                !selectedItem.online ||
                (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
                connecting
              }
              onClick={() => onPrimaryEnter(selectedItem, true)}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z" />
                <circle cx="12" cy="12" r="3" />
              </svg>
              <span>{t("proHome.toolViewMode")}</span>
            </button>
          )}

          {!isHeadless && (
            <button
              type="button"
              className={`kr-bento-action-pill${onWall ? " selected" : ""}`}
              onClick={onToggleWallPin}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <rect x="3" y="3" width="8" height="8" rx="1.5" />
                <rect x="13" y="3" width="8" height="8" rx="1.5" />
                <rect x="3" y="13" width="8" height="8" rx="1.5" />
                <rect x="13" y="13" width="8" height="8" rx="1.5" />
              </svg>
              <span>
                {onWall ? t("proHome.toolOnScreenWall") : t("proHome.toolMultiScreen")}
              </span>
            </button>
          )}

          {supportsTerminal && (
            <button
              type="button"
              className="kr-bento-action-pill"
              disabled={
                !selectedItem.online ||
                (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
                connecting
              }
              onClick={() => onOpenTerminal(selectedItem)}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <polyline points="4 17 10 11 4 5" />
                <line x1="12" y1="19" x2="20" y2="19" />
              </svg>
              <span>{t("terminal.toolRemoteTerminal")}</span>
            </button>
          )}

          <button
            type="button"
            className="kr-bento-action-pill"
            onClick={() => onRefreshDevice(selectedItem)}
          >
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
              <path d="M21 12a9 9 0 1 1-2.64-6.36" />
              <polyline points="21 3 21 9 15 9" />
            </svg>
            <span>{t("bento.refreshStateBtn")}</span>
          </button>

          {supportsSecondDisplay && onOpenWirelessSecondDisplay && (
            <button
              type="button"
              className="kr-bento-action-pill"
              disabled={!selectedItem.online}
              onClick={() => onOpenWirelessSecondDisplay(selectedItem.deviceId)}
            >
              <WirelessSecondDisplayIcon size={15} />
              <span>{t("secondDisplay.shortBtn")}</span>
            </button>
          )}
        </div>
      </section>

      {/* ROW 2: 3-Column Bento (Device Info | Quick Tools 2x4 | Live Telemetry) */}
      <section className="kr-bento-row-3col">
        {/* Card 2A: Device Info */}
        <div className="kr-bento-card">
          <div className="kr-bento-card-head">
            <span className="kr-bento-card-title">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="2" y="3" width="20" height="14" rx="2" />
                <line x1="8" y1="21" x2="16" y2="21" />
                <line x1="12" y1="17" x2="12" y2="21" />
              </svg>
              <span>{t("bento.deviceInfoTitle")}</span>
            </span>
          </div>

          <div className="kr-bento-kv-list">
            <div className="kr-bento-kv-row">
              <span className="kr-bento-kv-label">{t("bento.specOsVersion")}</span>
              <span className="kr-bento-kv-val" title={osBaseLabel}>
                {osBaseLabel}
              </span>
            </div>
            <div className="kr-bento-kv-row">
              <span className="kr-bento-kv-label">{t("bento.specResolution")}</span>
              <span className="kr-bento-kv-val">
                {isHeadless ? t("bento.headlessPty") : `${resTuple[0]} × ${resTuple[1]}`}
              </span>
            </div>
            <div className="kr-bento-kv-row">
              <span className="kr-bento-kv-label">{t("bento.specRefreshRate")}</span>
              <span className="kr-bento-kv-val">{isHeadless ? "—" : `${fpsVal} Hz`}</span>
            </div>
            <div className="kr-bento-kv-row">
              <span className="kr-bento-kv-label">{t("bento.specNetworkAddr")}</span>
              <span className="kr-bento-kv-val" title={displayIpAddr}>
                {displayIpAddr}
              </span>
            </div>
            <div className="kr-bento-kv-row">
              <span className="kr-bento-kv-label">{t("bento.specStatus")}</span>
              <span
                className="kr-bento-kv-val"
                style={{
                  color: selectedItem.online ? "var(--online-text)" : "var(--text-muted)",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 5,
                }}
              >
                <span
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: 999,
                    background: selectedItem.online ? "var(--online)" : "var(--text-muted)",
                  }}
                />
                <span>
                  {selectedItem.online
                    ? t("proHome.statusOnline")
                    : offlineAgoText || t("proHome.statusOffline")}
                </span>
                {selectedItem.kind === "connected" && (() => {
                  const chip = resolveHostTransportSummary(t, selectedItem.host, {
                    compact: false,
                    includeRtt: false,
                  });
                  return (
                    <span className={`kr-pro-transport-chip ${chip.tone}`}>
                      {chip.label}
                    </span>
                  );
                })()}
              </span>
            </div>
          </div>
        </div>

        {/* Card 2B: Quick Tools 2x4 Matrix */}
        <div className="kr-bento-card">
          <div className="kr-bento-card-head">
            <span className="kr-bento-card-title">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" />
              </svg>
              <span>{t("bento.quickToolsTitle")}</span>
            </span>
          </div>

          <div className="kr-bento-tools-grid">
            {/* Slot 1: Remote Reboot / Install APK */}
            {isAndroidOrVm && !isVm ? (
              <button
                type="button"
                className="kr-bento-tool-tile"
                disabled={selectedItem.kind !== "connected" || apkInstalling}
                onClick={onInstallApkQuick}
              >
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                  <polyline points="7 10 12 15 17 10" />
                  <line x1="12" y1="15" x2="12" y2="3" />
                </svg>
                <span className="kr-bento-tool-tile-label">{t("proHome.toolInstallApk")}</span>
              </button>
            ) : (
              <button
                type="button"
                className="kr-bento-tool-tile"
                disabled={!selectedItem.online || Boolean(quickBusyLabel)}
                title={
                  !supportsPowerControl && !isVm
                    ? t("bento.powerUpgradeHostHint")
                    : t("bento.toolReboot")
                }
                onClick={() => {
                  if (isVm && selectedItem.kind === "connected") {
                    onControlTarget(selectedItem.host.host_id, selectedItem.target.id, "stop");
                    window.setTimeout(
                      () =>
                        onControlTarget(
                          selectedItem.host.host_id,
                          selectedItem.target.id,
                          "start"
                        ),
                      1200
                    );
                    return;
                  }
                  if (selectedItem.kind === "connected" && !supportsPowerControl) {
                    onShowToast(t("bento.powerUpgradeHostHint"));
                    return;
                  }
                  setPowerConfirmAction("reboot");
                }}
              >
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12a9 9 0 1 1-3-6.7" />
                  <polyline points="21 3 21 9 15 9" />
                </svg>
                <span className="kr-bento-tool-tile-label">{t("bento.toolReboot")}</span>
              </button>
            )}

            {/* Slot 2: Shutdown / AMOLED Blackout */}
            {selectedItem.platformKind === "android" ? (
              <button
                type="button"
                className="kr-bento-tool-tile"
                disabled={selectedItem.kind !== "connected" || !selectedItem.online}
                onClick={() => {
                  if (selectedItem.kind === "connected") {
                    onControlTarget(
                      selectedItem.host.host_id,
                      selectedItem.target.id,
                      "blackout_on"
                    );
                  }
                }}
              >
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                </svg>
                <span className="kr-bento-tool-tile-label">{t("bento.toolBlackout")}</span>
              </button>
            ) : (
              <button
                type="button"
                className="kr-bento-tool-tile"
                disabled={(!selectedItem.online && !isVm) || Boolean(quickBusyLabel)}
                onClick={() => {
                  if (isVm && selectedItem.kind === "connected") {
                    onControlTarget(
                      selectedItem.host.host_id,
                      selectedItem.target.id,
                      selectedItem.online ? "stop" : "start"
                    );
                    return;
                  }
                  if (selectedItem.kind === "connected" && !supportsPowerControl) {
                    onShowToast(t("bento.powerUpgradeHostHint"));
                    return;
                  }
                  setPowerConfirmAction("shutdown");
                }}
              >
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
                  <line x1="12" y1="2" x2="12" y2="12" />
                </svg>
                <span className="kr-bento-tool-tile-label">{t("bento.toolShutdown")}</span>
              </button>
            )}

            {/* Slot 3: Lock Screen */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || isHeadless || Boolean(quickBusyLabel)}
              onClick={() => void handleQuickLockScreen()}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <rect x="3" y="11" width="18" height="11" rx="2" />
                <path d="M7 11V7a5 5 0 0 1 10 0v4" />
              </svg>
              <span className="kr-bento-tool-tile-label">{t("bento.toolLockScreen")}</span>
            </button>

            {/* Slot 4: Open Terminal (or Enter Phone on Android) */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || connecting}
              onClick={() => {
                if (supportsTerminal) {
                  onOpenTerminal(selectedItem);
                } else {
                  onPrimaryEnter(selectedItem, false);
                }
              }}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <rect x="3" y="4" width="18" height="16" rx="2" />
                <polyline points="7 10 10 12.5 7 15" />
                <line x1="12" y1="15" x2="16.5" y2="15" />
              </svg>
              <span className="kr-bento-tool-tile-label">
                {supportsTerminal ? t("bento.toolOpenTerminal") : t("proHome.enterPhoneBtn")}
              </span>
            </button>

            {/* Slot 5: Screen Record */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || isHeadless || connecting}
              onClick={() => {
                if (onStartControlWithRecording) {
                  onStartControlWithRecording(selectedItem);
                } else {
                  onPrimaryEnter(selectedItem, false);
                }
              }}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <polygon points="23 7 16 12 23 17 23 7" />
                <rect x="1" y="5" width="15" height="14" rx="2.5" />
              </svg>
              <span className="kr-bento-tool-tile-label">{t("bento.toolRecordScreen")}</span>
            </button>

            {/* Slot 6: Instant Screenshot */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || isHeadless || Boolean(quickBusyLabel)}
              onClick={() => void handleQuickScreenshot()}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="6" cy="6" r="3" />
                <circle cx="6" cy="18" r="3" />
                <line x1="20" y1="4" x2="8.12" y2="15.88" />
                <line x1="14.47" y1="14.48" x2="20" y2="20" />
                <line x1="8.12" y1="8.12" x2="12" y2="12" />
              </svg>
              <span className="kr-bento-tool-tile-label">
                {quickBusyLabel === "screenshot" ? "…" : t("bento.toolScreenshot")}
              </span>
            </button>

            {/* Slot 7: Send File */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || Boolean(quickBusyLabel)}
              onClick={() => quickSendFileRef.current?.click()}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <polyline points="17 8 12 3 7 8" />
                <line x1="12" y1="3" x2="12" y2="15" />
              </svg>
              <span className="kr-bento-tool-tile-label">{t("bento.toolSendFile")}</span>
            </button>

            {/* Slot 8: Receive File */}
            <button
              type="button"
              className="kr-bento-tool-tile"
              disabled={!selectedItem.online || connecting}
              onClick={() => onOpenTransfer(selectedItem)}
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                <polyline points="7 10 12 15 17 10" />
                <line x1="12" y1="15" x2="12" y2="3" />
              </svg>
              <span className="kr-bento-tool-tile-label">{t("bento.toolReceiveFile")}</span>
            </button>
          </div>
        </div>

        {/* Card 2C: Live Resource Status */}
        <div className="kr-bento-card">
          <div className="kr-bento-card-head">
            <span className="kr-bento-card-title">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <line x1="18" y1="20" x2="18" y2="10" />
                <line x1="12" y1="20" x2="12" y2="4" />
                <line x1="6" y1="20" x2="6" y2="14" />
              </svg>
              <span>{t("bento.liveStatusTitle")}</span>
            </span>
            {selectedItem.online && selectedItem.kind === "cloud" && (
              <button
                type="button"
                className="kr-btn"
                style={{ height: 24, padding: "0 8px", fontSize: 11 }}
                disabled={telemetryLoading}
                onClick={() => void handleProbeTelemetryNow()}
              >
                {telemetryLoading ? "…" : t("bento.probeStatusBtn")}
              </button>
            )}
          </div>

          <div className="kr-bento-meter-list">
            {/* CPU */}
            <div className="kr-bento-meter-item">
              <div className="kr-bento-meter-top">
                <span style={{ color: "var(--text-secondary)" }}>CPU</span>
                <span style={{ fontWeight: 700, color: "var(--text-strong)", fontVariantNumeric: "tabular-nums" }}>
                  {cpuPct !== null ? `${cpuPct}%` : "—"}
                </span>
              </div>
              <div className="kr-bento-meter-track">
                <div
                  className={`kr-bento-meter-fill${
                    (cpuPct ?? 0) >= 88 ? " crit" : (cpuPct ?? 0) >= 72 ? " warn" : ""
                  }`}
                  style={{ width: `${cpuPct ?? 0}%` }}
                />
              </div>
            </div>

            {/* Memory */}
            <div className="kr-bento-meter-item">
              <div className="kr-bento-meter-top">
                <span style={{ color: "var(--text-secondary)" }}>{t("bento.metricMemory")}</span>
                <span style={{ color: "var(--text-strong)", fontVariantNumeric: "tabular-nums" }}>
                  {memPct !== null && telemetry ? (
                    <>
                      <strong>{memPct}%</strong>{" "}
                      <span style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                        ({formatBytesHuman(telemetry.mem_used_bytes)} /{" "}
                        {formatBytesHuman(telemetry.mem_total_bytes)})
                      </span>
                    </>
                  ) : (
                    "—"
                  )}
                </span>
              </div>
              <div className="kr-bento-meter-track">
                <div
                  className={`kr-bento-meter-fill${
                    (memPct ?? 0) >= 90 ? " crit" : (memPct ?? 0) >= 75 ? " warn" : ""
                  }`}
                  style={{ width: `${memPct ?? 0}%` }}
                />
              </div>
            </div>

            {/* Disk */}
            <div className="kr-bento-meter-item">
              <div className="kr-bento-meter-top">
                <span style={{ color: "var(--text-secondary)" }}>
                  {telemetry?.disk_label
                    ? `${t("bento.metricDisk")} (${telemetry.disk_label})`
                    : t("bento.metricDisk")}
                </span>
                <span style={{ color: "var(--text-strong)", fontVariantNumeric: "tabular-nums" }}>
                  {diskPct !== null && telemetry ? (
                    <>
                      <strong>{diskPct}%</strong>{" "}
                      <span style={{ color: "var(--text-secondary)", fontSize: 11.5 }}>
                        ({formatBytesHuman(diskUsedBytes)} /{" "}
                        {formatBytesHuman(telemetry.disk_total_bytes)})
                      </span>
                    </>
                  ) : (
                    "—"
                  )}
                </span>
              </div>
              <div className="kr-bento-meter-track">
                <div
                  className={`kr-bento-meter-fill${
                    (diskPct ?? 0) >= 92 ? " crit" : (diskPct ?? 0) >= 80 ? " warn" : ""
                  }`}
                  style={{ width: `${diskPct ?? 0}%` }}
                />
              </div>
            </div>

            {/* Network TX / RX */}
            <div className="kr-bento-kv-row" style={{ marginTop: 2 }}>
              <span className="kr-bento-kv-label">{t("bento.metricNetwork")}</span>
              <span
                className="kr-bento-kv-val"
                style={{ fontSize: 12, color: "var(--text-secondary)" }}
              >
                ↑ {formatRateBytesPerSec(telemetry?.net_tx_bps)}{" "}
                <span style={{ margin: "0 4px" }} />
                ↓ {formatRateBytesPerSec(telemetry?.net_rx_bps)}
              </span>
            </div>
          </div>
        </div>
      </section>

      {/* ROW 3: 2-Column Bento (Display & Quick Entry | Favorite Devices) */}
      <section className="kr-bento-row-2col">
        {/* Card 3A: Display Preview & Quick Entry */}
        <div className="kr-bento-card">
          <div className="kr-bento-card-head">
            <span className="kr-bento-card-title">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="2" y="3" width="20" height="14" rx="2" />
                <line x1="8" y1="21" x2="16" y2="21" />
                <line x1="12" y1="17" x2="12" y2="21" />
              </svg>
              <span>
                {isAndroidOrVm
                  ? t("proHome.quickLaunchTitle")
                  : t("bento.displayEntryTitle")}
              </span>
            </span>

            {!isAndroidOrVm && displays.length > 1 && (
              <div style={{ display: "inline-flex", gap: 4 }}>
                {displays.map((d, idx) => (
                  <button
                    key={d.id}
                    type="button"
                    className={`kr-btn${idx === selectedMonitorIdx ? " active" : ""}`}
                    style={{ height: 25, padding: "0 8px", fontSize: 11.5 }}
                    onClick={() => setSelectedMonitorIdx(idx)}
                  >
                    #{idx + 1}
                  </button>
                ))}
              </div>
            )}
          </div>

          {isAndroidOrVm && selectedItem.kind === "connected" && remoteApps.length > 0 ? (
            <div className="kr-pro-app-grid" style={{ maxHeight: 112, overflowY: "auto" }}>
              {remoteApps.slice(0, 8).map((app) => (
                <div
                  key={app.package_name}
                  className="kr-pro-app-tile"
                  onClick={() =>
                    onLaunchAndroidApp(
                      selectedItem.host.host_id,
                      selectedItem.target,
                      app.package_name
                    )
                  }
                >
                  {app.icon_data_url ? (
                    <img
                      src={app.icon_data_url}
                      alt={app.label}
                      style={{ width: 34, height: 34, borderRadius: 8 }}
                    />
                  ) : (
                    <KukuLogo size={34} />
                  )}
                  <span className="kr-pro-app-name">{app.label}</span>
                </div>
              ))}
            </div>
          ) : (
            <div className="kr-bento-display-body">
              <div
                className="kr-bento-display-preview"
                onClick={() => onEnterDisplayTarget(selectedItem, activeDisplay)}
                title={t("proHome.enterDesktopBtn")}
              >
                {thumbUrl ? (
                  <img src={thumbUrl} alt={activeDisplay.name} />
                ) : (
                  <svg
                    width="100%"
                    height="100%"
                    viewBox="0 0 320 186"
                    preserveAspectRatio="xMidYMid slice"
                    aria-hidden="true"
                  >
                    <defs>
                      <linearGradient id="kr_wp_sky" x1="0" y1="0" x2="1" y2="1">
                        <stop offset="0%" stopColor="#dbeafe" />
                        <stop offset="52%" stopColor="#93c5fd" />
                        <stop offset="100%" stopColor="#3b82f6" />
                      </linearGradient>
                      <linearGradient id="kr_wp_petal" x1="0" y1="0" x2="1" y2="1">
                        <stop offset="0%" stopColor="#2563eb" />
                        <stop offset="100%" stopColor="#1e40af" />
                      </linearGradient>
                    </defs>
                    <rect width="320" height="186" fill="url(#kr_wp_sky)" />
                    <circle cx="160" cy="108" r="64" fill="url(#kr_wp_petal)" fillOpacity="0.82" />
                    <circle cx="192" cy="86" r="46" fill="#60a5fa" fillOpacity="0.72" />
                    <circle cx="132" cy="84" r="42" fill="#1d4ed8" fillOpacity="0.76" />
                    <rect
                      x="54"
                      y="164"
                      width="212"
                      height="10"
                      rx="5"
                      fill="#ffffff"
                      fillOpacity="0.65"
                    />
                  </svg>
                )}
              </div>

              <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                <div
                  style={{
                    fontSize: 14,
                    fontWeight: 700,
                    color: "var(--text-strong)",
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {isHeadless
                    ? t("bento.headlessPty")
                    : loadingApps && isAndroidOrVm
                    ? t("drawer.loadingApps")
                    : t("bento.displayPrimaryLabel", { index: selectedMonitorIdx + 1 })}
                </div>
                <div style={{ fontSize: 12.5, color: "var(--text-secondary)", fontVariantNumeric: "tabular-nums" }}>
                  {isHeadless
                    ? osBaseLabel
                    : `${resTuple[0]} × ${resTuple[1]}  |  ${fpsVal}Hz`}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 4, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ height: 32, padding: "0 14px", fontSize: 12.5 }}
                    disabled={
                      (!selectedItem.online && !isVm) ||
                      (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
                      connecting
                    }
                    onClick={() => onEnterDisplayTarget(selectedItem, activeDisplay)}
                  >
                    {isHeadless
                      ? t("terminal.enterTerminalBtn")
                      : isDesktop
                      ? t("proHome.enterDesktopBtn")
                      : t("proHome.enterPhoneBtn")}
                  </button>
                  {supportsSecondDisplay && onOpenWirelessSecondDisplay ? (
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 32, padding: "0 12px", fontSize: 12.5 }}
                      disabled={!selectedItem.online}
                      onClick={() => onOpenWirelessSecondDisplay(selectedItem.deviceId)}
                    >
                      {t("bento.displayExtendSettings")}
                    </button>
                  ) : isAndroidOrVm ? (
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 32, padding: "0 12px", fontSize: 12.5 }}
                      disabled={selectedItem.kind !== "connected" || apkInstalling}
                      onClick={onInstallApkQuick}
                    >
                      + {t("proHome.quickLaunchAddApk")}
                    </button>
                  ) : null}
                </div>
              </div>
            </div>
          )}
        </div>

        {/* Card 3B: Pinned Favorite Devices */}
        <div className="kr-bento-card">
          <div className="kr-bento-card-head">
            <span className="kr-bento-card-title">
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2" />
              </svg>
              <span>{t("bento.favoriteDevicesTitle")}</span>
            </span>
            <button
              type="button"
              onClick={onJumpToDeviceManager}
              style={{
                border: "none",
                background: "transparent",
                color: "var(--text-secondary)",
                fontSize: 12,
                cursor: "pointer",
                padding: 0,
              }}
            >
              {t("bento.viewMoreBtn")} ›
            </button>
          </div>

          {favoriteCards.length === 0 ? (
            <div style={{ fontSize: 12.5, color: "var(--text-secondary)", padding: "14px 0" }}>
              {t("bento.favoriteEmptyHint")}
            </div>
          ) : (
            <div className="kr-bento-fav-grid">
              {favoriteCards.map((fav) => (
                <div
                  key={fav.key}
                  className="kr-bento-fav-card"
                  onClick={() => onSelectDevice(fav.key)}
                  onDoubleClick={() => onPrimaryEnter(fav, false)}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                    <WorkbenchPlatformTile kind={fav.platformKind} size={30} />
                    <button
                      type="button"
                      title={
                        fav.favorite ? t("bento.favoritedBtn") : t("bento.setFavoriteBtn")
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        onToggleDeviceFavorite(fav.deviceId);
                      }}
                      style={{
                        border: "none",
                        background: "transparent",
                        color: fav.favorite ? "#f59e0b" : "var(--text-muted)",
                        cursor: "pointer",
                        padding: 2,
                        fontSize: 13,
                        lineHeight: 1,
                      }}
                    >
                      {fav.favorite ? "★" : "☆"}
                    </button>
                  </div>
                  <div
                    style={{
                      fontSize: 12.5,
                      fontWeight: 600,
                      color: "var(--text-strong)",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                    title={fav.displayTitle}
                  >
                    {fav.displayTitle}
                  </div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 5,
                      fontSize: 11.5,
                      color: fav.online ? "var(--online-text)" : "var(--text-muted)",
                    }}
                  >
                    <span
                      style={{
                        width: 6,
                        height: 6,
                        borderRadius: 999,
                        background: fav.online ? "var(--online)" : "var(--text-muted)",
                        flexShrink: 0,
                      }}
                    />
                    <span>
                      {fav.online ? t("proHome.statusOnline") : t("proHome.statusOffline")}
                    </span>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </section>

      {/* ROW 4: 3-Column Bottom Knowledge, Changelog & FAQ Strip */}
      <section className="kr-bento-row-footer">
        <button
          type="button"
          className="kr-bento-footer-card"
          onClick={() => setGuideModalOpen(true)}
        >
          <span className="kr-bento-footer-ico">
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z" />
              <path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z" />
            </svg>
          </span>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("bento.guideCardTitle")}
            </div>
            <div
              style={{
                fontSize: 11.5,
                color: "var(--text-secondary)",
                marginTop: 2,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {t("bento.guideCardSub")}
            </div>
          </div>
          <span style={{ color: "var(--text-muted)", fontSize: 15 }}>›</span>
        </button>

        <button
          type="button"
          className="kr-bento-footer-card"
          onClick={onOpenChangelogModal}
        >
          <span className="kr-bento-footer-ico">
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <path d="M12 3l1.9 5.8L20 10.7l-6.1 1.9L12 18.5l-1.9-5.9L4 10.7l6.1-1.9L12 3z" />
            </svg>
          </span>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("bento.changelogCardTitle")}
            </div>
            <div
              style={{
                fontSize: 11.5,
                color: "var(--text-secondary)",
                marginTop: 2,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              title={changelogSubText}
            >
              {changelogSubText}
            </div>
          </div>
          <span style={{ color: "var(--text-muted)", fontSize: 15 }}>›</span>
        </button>

        <button
          type="button"
          className="kr-bento-footer-card"
          onClick={onOpenFaqFeedbackModal}
        >
          <span className="kr-bento-footer-ico">
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="9.5" />
              <path d="M9.3 9a2.8 2.8 0 0 1 5.3 1c0 1.8-2.6 2.3-2.6 3.8" />
              <circle cx="12" cy="17.3" r="0.8" fill="currentColor" />
            </svg>
          </span>
          <div style={{ flex: 1, minWidth: 0 }}>
            <div style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("bento.faqCardTitle")}
            </div>
            <div
              style={{
                fontSize: 11.5,
                color: "var(--text-secondary)",
                marginTop: 2,
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
            >
              {t("bento.faqCardSub")}
            </div>
          </div>
          <span style={{ color: "var(--text-muted)", fontSize: 15 }}>›</span>
        </button>
      </section>

      {/* Device Remark Edit Modal */}
      {remarkModalOpen && (
        <div
          className="kr-modal-backdrop"
          onClick={() => setRemarkModalOpen(false)}
          style={{ zIndex: 120 }}
        >
          <div
            className="kr-card"
            onClick={(e) => e.stopPropagation()}
            style={{ width: 380, maxWidth: "92vw", padding: "18px 20px" }}
          >
            <div style={{ fontSize: 15, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("bento.remarkModalTitle")}
            </div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 4 }}>
              {selectedItem.rawTitle}
            </div>
            <input
              className="kr-input"
              autoFocus
              maxLength={48}
              value={remarkDraft}
              placeholder={t("bento.remarkPlaceholder")}
              style={{ marginTop: 12 }}
              onChange={(e) => setRemarkDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  onSetDeviceRemark(selectedItem.deviceId, remarkDraft);
                  setRemarkModalOpen(false);
                }
              }}
            />
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 14 }}>
              {selectedItem.remark && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ marginRight: "auto" }}
                  onClick={() => {
                    onSetDeviceRemark(selectedItem.deviceId, "");
                    setRemarkModalOpen(false);
                  }}
                >
                  {t("bento.remarkClearBtn")}
                </button>
              )}
              <button
                type="button"
                className="kr-btn"
                onClick={() => setRemarkModalOpen(false)}
              >
                {t("bento.cancelBtn")}
              </button>
              <button
                type="button"
                className="kr-btn primary"
                onClick={() => {
                  onSetDeviceRemark(selectedItem.deviceId, remarkDraft);
                  setRemarkModalOpen(false);
                }}
              >
                {t("bento.saveBtn")}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* 2-Step Host Power Confirmation Modal */}
      {powerConfirmAction && (
        <div
          className="kr-modal-backdrop"
          onClick={() => !powerBusy && setPowerConfirmAction(null)}
          style={{ zIndex: 125 }}
        >
          <div
            className="kr-card"
            onClick={(e) => e.stopPropagation()}
            style={{ width: 400, maxWidth: "92vw", padding: "18px 20px" }}
          >
            <div style={{ fontSize: 15.5, fontWeight: 700, color: "var(--text-strong)" }}>
              {powerConfirmAction === "reboot"
                ? t("bento.confirmRebootTitle")
                : t("bento.confirmShutdownTitle")}
            </div>
            <div
              style={{
                fontSize: 12.5,
                color: "var(--text-secondary)",
                lineHeight: 1.6,
                marginTop: 8,
              }}
            >
              {powerConfirmAction === "reboot"
                ? t("bento.confirmRebootDesc", { name: selectedItem.displayTitle })
                : t("bento.confirmShutdownDesc", { name: selectedItem.displayTitle })}
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 16 }}>
              <button
                type="button"
                className="kr-btn"
                disabled={powerBusy}
                onClick={() => setPowerConfirmAction(null)}
              >
                {t("bento.cancelBtn")}
              </button>
              <button
                type="button"
                className="kr-btn danger"
                disabled={powerBusy}
                onClick={() => void handleConfirmPowerControl()}
              >
                {powerBusy
                  ? "…"
                  : powerConfirmAction === "reboot"
                  ? t("bento.toolReboot")
                  : t("bento.toolShutdown")}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Built-in 3-Minute Quick Start Guide Modal */}
      {guideModalOpen && (
        <div
          className="kr-modal-backdrop"
          onClick={() => setGuideModalOpen(false)}
          style={{ zIndex: 120 }}
        >
          <div
            className="kr-card"
            onClick={(e) => e.stopPropagation()}
            style={{ width: 480, maxWidth: "92vw", padding: "20px 22px" }}
          >
            <div style={{ fontSize: 16, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("bento.guideModalTitle")}
            </div>
            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 10,
                marginTop: 14,
                fontSize: 13,
                color: "var(--text-secondary)",
                lineHeight: 1.6,
              }}
            >
              <div>1. {t("bento.guideStep1")}</div>
              <div>2. {t("bento.guideStep2")}</div>
              <div>3. {t("bento.guideStep3")}</div>
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 16 }}>
              <button
                type="button"
                className="kr-btn primary"
                onClick={() => setGuideModalOpen(false)}
              >
                {t("bento.gotItBtn")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export function WorkbenchDeviceManagerView({
  t,
  items,
  nowMs,
  onSelectAndGoHome,
  onPrimaryEnter,
  onOpenTransfer,
  onOpenAddModal,
  onOpenGroupModal,
  onToggleFavorite,
  onSetRemark,
}: {
  t: (key: string, params?: Record<string, string | number>) => string;
  items: WorkbenchDeviceItem[];
  nowMs: number;
  onSelectAndGoHome: (key: string) => void;
  onPrimaryEnter: (item: WorkbenchDeviceItem) => void;
  onOpenTransfer: (item: WorkbenchDeviceItem) => void;
  onOpenAddModal: () => void;
  onOpenGroupModal: () => void;
  onToggleFavorite: (deviceId: string) => void;
  onSetRemark: (deviceId: string, currentRemark: string, rawTitle: string) => void;
}) {
  const [filter, setFilter] = useState<"all" | "online" | "fav" | "offline">("all");

  const visible = useMemo(() => {
    return items.filter((item) => {
      if (filter === "online") return item.online;
      if (filter === "fav") return item.favorite;
      if (filter === "offline") return !item.online;
      return true;
    });
  }, [items, filter]);

  return (
    <div className="kr-bento-canvas">
      <div
        className="kr-bento-card"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          flexWrap: "wrap",
          gap: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          {(["all", "online", "fav", "offline"] as const).map((f) => (
            <button
              key={f}
              type="button"
              className={`kr-btn${filter === f ? " active" : ""}`}
              onClick={() => setFilter(f)}
            >
              {f === "all"
                ? `${t("bento.filterAll")} (${items.length})`
                : f === "online"
                ? `${t("proHome.statusOnline")} (${items.filter((i) => i.online).length})`
                : f === "fav"
                ? `${t("bento.favoriteDevicesTitle")} (${items.filter((i) => i.favorite).length})`
                : `${t("proHome.statusOffline")} (${items.filter((i) => !i.online).length})`}
            </button>
          ))}
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <button type="button" className="kr-btn" onClick={onOpenGroupModal}>
            {t("mobile.groupModalTitle")}
          </button>
          <button type="button" className="kr-btn primary" onClick={onOpenAddModal}>
            + {t("mobile.addDeviceBtn")}
          </button>
        </div>
      </div>

      <div className="kr-wb-mgr-grid">
        {visible.map((item) => {
          const ago = !item.online ? formatRelativeOfflineAgo(item.lastSeenMs, nowMs, t) : "";
          return (
            <div
              key={item.key}
              className="kr-bento-card"
              style={{ display: "flex", flexDirection: "column", gap: 12 }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: 11 }}>
                <WorkbenchPlatformTile kind={item.platformKind} size={38} />
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div
                    style={{
                      fontSize: 13.5,
                      fontWeight: 700,
                      color: "var(--text-strong)",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {item.displayTitle}
                  </div>
                  <div
                    style={{
                      fontSize: 11.5,
                      color: item.online ? "var(--online-text)" : "var(--text-muted)",
                      marginTop: 2,
                      display: "flex",
                      alignItems: "center",
                      gap: 6,
                      flexWrap: "wrap",
                    }}
                  >
                    <span>
                      ●{" "}
                      {item.online
                        ? t("proHome.statusOnline")
                        : ago
                        ? `${t("proHome.statusOffline")} · ${ago}`
                        : t("proHome.statusOffline")}
                    </span>
                    {item.kind === "connected" && (() => {
                      const chip = resolveHostTransportSummary(t, item.host, {
                        compact: true,
                        includeRtt: true,
                      });
                      return (
                        <span className={`kr-pro-transport-chip ${chip.tone}`}>
                          {chip.label}
                        </span>
                      );
                    })()}
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => onToggleFavorite(item.deviceId)}
                  style={{
                    border: "none",
                    background: "transparent",
                    color: item.favorite ? "#f59e0b" : "var(--text-muted)",
                    fontSize: 16,
                    cursor: "pointer",
                  }}
                >
                  {item.favorite ? "★" : "☆"}
                </button>
              </div>

              <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="kr-btn primary"
                  style={{ flex: 1, height: 30, fontSize: 12 }}
                  disabled={!item.online && item.platformKind !== "vm"}
                  onClick={() => onPrimaryEnter(item)}
                >
                  {t("bento.remoteControlBtn")}
                </button>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 30, fontSize: 12 }}
                  disabled={!item.online}
                  onClick={() => onOpenTransfer(item)}
                >
                  {t("proHome.toolFileTransfer")}
                </button>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 30, fontSize: 12 }}
                  onClick={() => onSetRemark(item.deviceId, item.remark ?? "", item.rawTitle)}
                >
                  {t("bento.remarkBtn")}
                </button>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 30, fontSize: 12 }}
                  onClick={() => onSelectAndGoHome(item.key)}
                >
                  {t("bento.detailBtn")}
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function WorkbenchToolboxView({
  t,
  selectedItem,
  hasSecondDisplay,
  onOpenTerminal,
  onOpenTransfer,
  onOpenWall,
  onOpenSecondDisplay,
  onInstallApk,
  onOpenSettings,
}: {
  t: (key: string, params?: Record<string, string | number>) => string;
  selectedItem: WorkbenchDeviceItem | null;
  hasSecondDisplay: boolean;
  onOpenTerminal: () => void;
  onOpenTransfer: () => void;
  onOpenWall: () => void;
  onOpenSecondDisplay: () => void;
  onInstallApk: () => void;
  onOpenSettings: () => void;
}) {
  const cards = [
    {
      id: "terminal",
      title: t("terminal.toolRemoteTerminal"),
      desc: t("bento.toolboxTerminalDesc"),
      disabled: !selectedItem || !selectedItem.online,
      onClick: onOpenTerminal,
    },
    {
      id: "second_display",
      title: t("secondDisplay.title"),
      desc: t("bento.toolboxSecondDisplayDesc"),
      disabled: !hasSecondDisplay,
      onClick: onOpenSecondDisplay,
    },
    {
      id: "transfer",
      title: t("proHome.toolFileTransfer"),
      desc: t("bento.toolboxTransferDesc"),
      disabled: false,
      onClick: onOpenTransfer,
    },
    {
      id: "wall",
      title: t("proHome.toolbarWall"),
      desc: t("bento.toolboxWallDesc"),
      disabled: false,
      onClick: onOpenWall,
    },
    {
      id: "apk",
      title: t("proHome.toolInstallApk"),
      desc: t("bento.toolboxApkDesc"),
      disabled:
        !selectedItem ||
        selectedItem.kind !== "connected" ||
        (selectedItem.platformKind !== "android" && selectedItem.platformKind !== "vm"),
      onClick: onInstallApk,
    },
    {
      id: "settings_mcp",
      title: t("bento.toolboxMcpSecurityTitle"),
      desc: t("bento.toolboxMcpSecurityDesc"),
      disabled: false,
      onClick: onOpenSettings,
    },
  ];

  return (
    <div className="kr-bento-canvas">
      <div className="kr-wb-toolbox-grid">
        {cards.map((c) => (
          <div
            key={c.id}
            className="kr-bento-card"
            style={{ display: "flex", flexDirection: "column", justifyContent: "space-between", gap: 14 }}
          >
            <div>
              <div style={{ fontSize: 14.5, fontWeight: 700, color: "var(--text-strong)" }}>
                {c.title}
              </div>
              <div
                style={{
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginTop: 6,
                  lineHeight: 1.55,
                }}
              >
                {c.desc}
              </div>
            </div>
            <button
              type="button"
              className="kr-btn primary"
              style={{ alignSelf: "flex-start", height: 32, padding: "0 14px" }}
              disabled={c.disabled}
              onClick={c.onClick}
            >
              {t("bento.openToolBtn")}
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}
