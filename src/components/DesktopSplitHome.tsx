import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { remoteApi } from "../api/remote";
import { useOfficialAnnouncementsState } from "./UpdateAndAnnouncementCenter";
import { resolveEffectiveAvatar, UserAvatar } from "./UserAvatar";
import type {
  AccountSessionView,
  AgentHostStatusView,
  ConnectedHostView,
  DiscoveredPeer,
  MeshNodeSummary,
  PrivateCloudStatusView,
  RemoteAppEntry,
  RemoteNodeKind,
  RemoteTargetSummary,
  SavedHostBookmark,
} from "../types/remote";
import {
  isDeviceOnScreenWall,
  type PersistedWallItem,
} from "../utils/screenWallEngine";
import {
  DeviceGroupManagerModal,
  useCustomDeviceGroups,
  type AssignableDeviceSummary,
} from "../utils/deviceGroups";
import { GroupFolderIcon, KukuLogo, MoonIcon, SearchIcon, SunIcon, WirelessSecondDisplayIcon } from "./Icons";
import { isDesktopTargetSecondDisplayEligible, isMeshNodeSecondDisplayEligible } from "./WirelessSecondDisplayModal";

export interface DesktopSplitHomeProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  theme: "dark" | "light";
  onToggleTheme: () => void;
  displayVersion: string;
  activeSection:
    | "devices"
    | "wall"
    | "stage"
    | "apps"
    | "transfer"
    | "settings"
    | "terminal"
    | "assist";
  onChangeSection: (sec: "devices" | "wall" | "stage" | "transfer" | "terminal") => void;
  transferSubView?: ReactNode;
  account: AccountSessionView | null;
  privateCloud: PrivateCloudStatusView | null;
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  discovered: DiscoveredPeer[];
  bookmarks: SavedHostBookmark[];
  thumbnails: Record<string, string>;
  agentHostStatus: AgentHostStatusView | null;
  wallCount: number;
  wallPinnedItems: PersistedWallItem[];
  searchQuery: string;
  setSearchQuery: (q: string) => void;
  scanning: boolean;
  connecting: boolean;
  onScanLan: () => void;
  onRefreshSync: () => void;
  onOpenAddModal: () => void;
  onOpenAuthModal: (mode: "qr" | "login" | "register" | "private") => void;
  onOpenSettings: () => void;
  onOpenFeedback: () => void;
  onSignOut?: () => void;
  onEnterVmControl: (hostId: string, target: RemoteTargetSummary, viewOnly?: boolean) => void;
  onEnterCloudTarget: (
    node: MeshNodeSummary,
    targetId: string,
    dest: "window" | "transfer" | "terminal",
    viewOnly?: boolean
  ) => void;
  onToggleWallPin: (item: {
    hostId: string;
    targetId: string;
    label: string;
    platform: string;
    nodeKind?: RemoteNodeKind;
    savedAddr?: string | null;
  }) => void;
  onOpenTransferForTarget: (hostId: string, targetId: string) => void;
  onOpenTerminalForTarget: (hostId: string, targetId: string) => void;
  onConnectCloudNode: (node: MeshNodeSummary, targetId?: string, viewOnly?: boolean) => void;
  onConnectAddr: (
    label: string,
    addr: string,
    requiresPin: boolean,
    savedPin?: string | null
  ) => void;
  onConnectAssistInput: (partnerIdOrAddr: string, verifyCode: string) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "clone" | "blackout_on" | "blackout_off"
  ) => void;
  onRefreshHostTargets: (hostId: string) => void;
  onDisconnectHost: (hostId: string) => void;
  onToggleLocalHosting: (enable: boolean) => void;
  onDisconnectAllControllers: () => void;
  onShowToast: (msg: string) => void;
  pendingConnect?: {
    label: string;
    subtitle?: string;
    hostId?: string;
    dest: "window" | "wall" | "transfer" | "terminal" | "none";
  } | null;
  onCancelPendingConnect?: () => void;
  onRemoveBookmark?: (hostId: string, addr: string, label: string) => void;
  localAvatar?: string;
  onOpenAvatarPicker?: () => void;
  hasWirelessSecondDisplayTarget?: boolean;
  onOpenWirelessSecondDisplay?: (preferredHostId?: string) => void;
}

type SidebarItem =
  | {
      key: string;
      group: "my" | "vm";
      kind: "connected";
      host: ConnectedHostView;
      target: RemoteTargetSummary;
      platformKind: "windows" | "macos" | "linux" | "android" | "harmony" | "vm";
      title: string;
      online: boolean;
      controlledBySelf: boolean;
    }
  | {
      key: string;
      group: "my" | "vm";
      kind: "cloud";
      node: MeshNodeSummary;
      target: RemoteTargetSummary | null;
      platformKind: "windows" | "macos" | "linux" | "android" | "harmony" | "vm";
      title: string;
      online: boolean;
      hostDisabled: boolean;
    };

function detectPlatformKind(
  osPlatform: string,
  nodeKind?: string | null,
  isVm = false
): "windows" | "macos" | "linux" | "android" | "harmony" | "vm" {
  if (isVm || nodeKind === "kuku_vm_instance") return "vm";
  const p = osPlatform.toLowerCase();
  if (
    nodeKind === "harmony_os_mobile" ||
    nodeKind === "harmony_os_desktop" ||
    p.includes("harmony") ||
    p.includes("ohos")
  ) {
    return "harmony";
  }
  if (nodeKind === "windows_desktop" || p.includes("win")) return "windows";
  if (nodeKind === "mac_os_desktop" || p.includes("mac") || p.includes("darwin")) return "macos";
  if (nodeKind === "linux_desktop" || nodeKind === "linux_server" || p.includes("linux"))
    return "linux";
  return "android";
}

function isVmEntry(targets: RemoteTargetSummary[], nodeKind?: string | null): boolean {
  if (nodeKind === "kuku_vm_instance") return true;
  return targets.some(
    (tg) =>
      tg.capabilities.node_kind === "kuku_vm_instance" ||
      Boolean(tg.capabilities.android?.supports_vm_lifecycle)
  );
}

function PlatformBadgeIcon({
  kind,
  size = 32,
}: {
  kind: "windows" | "macos" | "linux" | "android" | "harmony" | "vm";
  size?: number;
}) {
  const iconSz = Math.round(size * 0.56);
  if (kind === "vm") {
    return <KukuLogo size={size} />;
  }
  const bg =
    kind === "windows"
      ? "rgba(99, 102, 241, 0.12)"
      : kind === "macos"
      ? "rgba(168, 85, 247, 0.11)"
      : kind === "harmony"
      ? "rgba(14, 165, 233, 0.13)"
      : kind === "android"
      ? "rgba(6, 182, 212, 0.12)"
      : "rgba(99, 102, 241, 0.1)";
  const fg =
    kind === "windows"
      ? "var(--accent)"
      : kind === "macos"
      ? "#a855f7"
      : kind === "harmony"
      ? "#0284c7"
      : kind === "android"
      ? "#06b6d4"
      : "var(--accent)";

  return (
    <div
      style={{
        width: size,
        height: size,
        borderRadius: Math.round(size * 0.26),
        background: bg,
        color: fg,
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

function formatDurationShort(connectedAtMs: number, nowMs: number): string {
  const secs = Math.max(0, Math.floor((nowMs - connectedAtMs) / 1000));
  const mm = String(Math.floor(secs / 60)).padStart(2, "0");
  const ss = String(secs % 60).padStart(2, "0");
  return `${mm}:${ss}`;
}

export function DesktopSplitHome(props: DesktopSplitHomeProps) {
  const {
    t,
    theme,
    onToggleTheme,
    displayVersion,
    activeSection,
    onChangeSection,
    transferSubView,
    account,
    privateCloud,
    hosts,
    cloudNodes,
    discovered,
    bookmarks,
    thumbnails,
    agentHostStatus,
    wallCount,
    wallPinnedItems,
    searchQuery,
    setSearchQuery,
    scanning,
    connecting,
    onScanLan,
    onRefreshSync,
    onOpenAddModal,
    onOpenAuthModal,
    onOpenSettings,
    onOpenFeedback,
    onSignOut,
    onEnterVmControl,
    onEnterCloudTarget,
    onToggleWallPin,
    onOpenTransferForTarget,
    onOpenTerminalForTarget,
    onConnectCloudNode,
    onConnectAddr,
    onConnectAssistInput,
    onControlTarget,
    onRefreshHostTargets,
    onDisconnectHost,
    onToggleLocalHosting,
    onDisconnectAllControllers,
    onShowToast,
    pendingConnect = null,
    onCancelPendingConnect,
    onRemoveBookmark,
    localAvatar = "",
    onOpenAvatarPicker,
    hasWirelessSecondDisplayTarget = false,
    onOpenWirelessSecondDisplay,
  } = props;

  const isMacClient =
    typeof navigator !== "undefined" && /macintosh|mac os x/i.test(navigator.userAgent);

  const [paneMode, setPaneMode] = useState<"device" | "assist">("device");
  const [selectedItemKey, setSelectedItemKey] = useState<string | null>(null);
  const [collapsedSec, setCollapsedSec] = useState<Record<string, boolean>>({});
  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const {
    groups: customGroups,
    createGroup,
    renameGroup,
    deleteGroup,
    toggleDeviceInGroup,
    isDeviceInGroup,
  } = useCustomDeviceGroups();
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const { unreadCount: unreadNotices } = useOfficialAnnouncementsState();
  const [userMenuOpen, setUserMenuOpen] = useState(false);
  const [partnerIdInput, setPartnerIdInput] = useState("");
  const [partnerCodeInput, setPartnerCodeInput] = useState("");
  const [remoteApps, setRemoteApps] = useState<RemoteAppEntry[]>([]);
  const [loadingApps, setLoadingApps] = useState(false);
  const [apkInstalling, setApkInstalling] = useState(false);
  const apkPickerRef = useRef<HTMLInputElement | null>(null);
  const userMenuRef = useRef<HTMLDivElement | null>(null);
  const moreMenuRef = useRef<HTMLDivElement | null>(null);
  const [nowTickMs, setNowTickMs] = useState(() => Date.now());

  useEffect(() => {
    if (!userMenuOpen && !moreMenuOpen) return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (userMenuOpen && userMenuRef.current && target && !userMenuRef.current.contains(target)) {
        setUserMenuOpen(false);
      }
      if (moreMenuOpen && moreMenuRef.current && target && !moreMenuRef.current.contains(target)) {
        setMoreMenuOpen(false);
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => window.removeEventListener("pointerdown", onPointerDown, true);
  }, [userMenuOpen, moreMenuOpen]);

  useEffect(() => {
    if ((agentHostStatus?.active_controllers?.length ?? 0) === 0) return;
    const id = window.setInterval(() => setNowTickMs(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [agentHostStatus?.active_controllers?.length]);

  const selfDeviceId =
    agentHostStatus?.host_id || account?.device_id || privateCloud?.device_id || "";
  const q = searchQuery.trim().toLowerCase();

  const sidebarItems = useMemo<SidebarItem[]>(() => {
    const out: SidebarItem[] = [];
    const liveHosts = hosts.filter(
      (h) => h.connected && (!selfDeviceId || h.host_id !== selfDeviceId)
    );
    const connectedIds = new Set(liveHosts.map((h) => h.host_id));

    for (const h of liveHosts) {
      const vmHost = isVmEntry(h.targets);
      if (vmHost) {
        for (const tg of h.targets) {
          out.push({
            key: `dev:${h.host_id}:${tg.id}`,
            group: "vm",
            kind: "connected",
            host: h,
            target: tg,
            platformKind: "vm",
            title: tg.name || h.host_name,
            online: tg.status === "running" || tg.status === "online",
            controlledBySelf: true,
          });
        }
      } else {
        const primary: RemoteTargetSummary = h.targets[0] ?? {
          id: "display-0",
          name: h.host_name,
          status: "online",
          resolution: [1920, 1080] as [number, number],
          refresh_rate: 60,
          android_api: null,
          capabilities: {
            node_kind: "windows_desktop",
            media: {
              codecs: ["h264"],
              supports_yuv444: false,
              supports_audio_capture: false,
              max_refresh_rate: 60,
            },
            input: {
              multitouch_slots: 0,
              hid_keyboard: true,
              gamepad: true,
              relative_mouse: true,
              cursor_shape_sync: true,
            },
            transfer: {
              clipboard_sync: true,
              chunked_file_transfer: true,
            },
            android: null,
            desktop: {
              monitor_count: 1,
              supports_session_lock: true,
              supports_uac_elevation: false,
            },
          },
        };
        out.push({
          key: `dev:${h.host_id}:primary`,
          group: "my",
          kind: "connected",
          host: h,
          target: primary,
          platformKind: detectPlatformKind(h.host_platform, primary.capabilities.node_kind, false),
          title: h.host_name,
          online: true,
          controlledBySelf: true,
        });
      }
    }

    for (const n of cloudNodes) {
      if (
        connectedIds.has(n.device_id) ||
        (selfDeviceId && n.device_id === selfDeviceId) ||
        n.device_id === account?.device_id
      ) {
        continue;
      }
      const vmHost = isVmEntry(n.targets, n.node_kind);
      if (vmHost && n.targets.length > 0) {
        for (const tg of n.targets) {
          out.push({
            key: `dev:${n.device_id}:${tg.id}`,
            group: "vm",
            kind: "cloud",
            node: n,
            target: tg,
            platformKind: "vm",
            title: tg.name || n.display_name,
            online: n.online && (tg.status === "running" || tg.status === "online"),
            hostDisabled: false,
          });
        }
      } else {
        const pKind = detectPlatformKind(n.os_platform, n.node_kind, vmHost);
        out.push({
          key: `dev:${n.device_id}:primary`,
          group: vmHost ? "vm" : "my",
          kind: "cloud",
          node: n,
          target: n.targets[0] ?? null,
          platformKind: pKind,
          title: n.display_name,
          online: n.online,
          hostDisabled: n.online && n.krp_port <= 0 && pKind !== "vm",
        });
      }
    }

    return out;
  }, [hosts, cloudNodes, selfDeviceId, account?.device_id]);

  const filteredItems = useMemo(
    () =>
      sidebarItems.filter((item) => {
        if (!q) return true;
        return item.title.toLowerCase().includes(q);
      }),
    [sidebarItems, q]
  );

  const myDevices = filteredItems.filter((i) => i.group === "my");
  const vmDevices = filteredItems.filter((i) => i.group === "vm");

  const assignableDevices = useMemo<AssignableDeviceSummary[]>(() => {
    const seen = new Set<string>();
    const list: AssignableDeviceSummary[] = [];
    for (const item of sidebarItems) {
      const id = item.kind === "connected" ? item.host.host_id : item.node.device_id;
      if (!seen.has(id)) {
        seen.add(id);
        list.push({ id, name: item.title });
      }
    }
    return list;
  }, [sidebarItems]);

  // Auto-select first available device so NowDevice is immediately populated,
  // while keeping the same device selected when its key transitions across connect/disconnect.
  useEffect(() => {
    if (sidebarItems.length === 0) {
      setSelectedItemKey(null);
      return;
    }
    if (selectedItemKey && sidebarItems.some((i) => i.key === selectedItemKey)) {
      return;
    }
    if (selectedItemKey?.startsWith("dev:")) {
      const rest = selectedItemKey.slice(4);
      const sepIdx = rest.lastIndexOf(":");
      const devId = sepIdx > 0 ? rest.slice(0, sepIdx) : rest;
      const sameDev = sidebarItems.find((i) => i.key.startsWith(`dev:${devId}:`));
      if (sameDev) {
        setSelectedItemKey(sameDev.key);
        return;
      }
    }
    const preferred = sidebarItems.find((i) => i.group === "my") ?? sidebarItems[0];
    setSelectedItemKey(preferred.key);
  }, [sidebarItems, selectedItemKey]);

  const selectedItem = useMemo(
    () => sidebarItems.find((i) => i.key === selectedItemKey) ?? sidebarItems[0] ?? null,
    [sidebarItems, selectedItemKey]
  );

  const selectedAndroidCapable = Boolean(
    selectedItem &&
      (selectedItem.platformKind === "vm" || selectedItem.platformKind === "android")
  );

  // Load Quick Launch apps automatically when a connected Android / KuKuVM target is selected
  useEffect(() => {
    if (
      !selectedItem ||
      selectedItem.kind !== "connected" ||
      !selectedAndroidCapable ||
      !selectedItem.online
    ) {
      setRemoteApps([]);
      return;
    }
    let cancelled = false;
    setLoadingApps(true);
    void remoteApi
      .listRemoteApps(selectedItem.host.host_id, selectedItem.target.id)
      .then((list) => {
        if (!cancelled) setRemoteApps(list.slice(0, 16));
      })
      .catch(() => {
        if (!cancelled) setRemoteApps([]);
      })
      .finally(() => {
        if (!cancelled) setLoadingApps(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    selectedItem?.key,
    selectedItem?.kind,
    selectedItem?.online,
    selectedAndroidCapable,
  ]);

  const unconnectedDiscovered = useMemo(() => {
    const connIds = new Set(hosts.filter((h) => h.connected).map((h) => h.host_id));
    return discovered.filter(
      (p) => (!selfDeviceId || p.beacon.host_id !== selfDeviceId) && !connIds.has(p.beacon.host_id)
    );
  }, [discovered, hosts, selfDeviceId]);

  const localPeerCodeRaw = privateCloud?.peer_code || "";
  const formattedLocalPeerCode = localPeerCodeRaw
    ? localPeerCodeRaw.replace(/(\d{3})(?=\d)/g, "$1 ")
    : "— — —";

  const handlePrimaryEnter = (item: SidebarItem, viewOnly = false) => {
    if (item.kind === "connected") {
      if (
        item.platformKind === "vm" &&
        !item.online &&
        item.target.capabilities.android?.supports_vm_lifecycle
      ) {
        onControlTarget(item.host.host_id, item.target.id, "start");
        return;
      }
      if (
        item.target.capabilities.node_kind === "linux_server" ||
        item.target.resolution[0] === 0
      ) {
        onOpenTerminalForTarget(item.host.host_id, item.target.id);
        return;
      }
      onEnterVmControl(item.host.host_id, item.target, viewOnly);
      return;
    }
    if (!item.online || item.hostDisabled || connecting) return;
    if (item.node.node_kind === "linux_server") {
      onEnterCloudTarget(item.node, item.target?.id ?? "primary", "terminal", false);
      return;
    }
    if (item.target) {
      onEnterCloudTarget(item.node, item.target.id, "window", viewOnly);
    } else {
      onConnectCloudNode(item.node, undefined, viewOnly);
    }
  };

  const handleInstallApkQuick = () => {
    if (!selectedItem || selectedItem.kind !== "connected" || apkInstalling) return;
    apkPickerRef.current?.click();
  };

  const handlePickedApkFile = async (file: File) => {
    if (!selectedItem || selectedItem.kind !== "connected" || apkInstalling) return;
    try {
      setApkInstalling(true);
      const staged = await remoteApi.stageLocalPackageFile(file);
      const outcome = await remoteApi.installLocalPackageToRemote(
        selectedItem.host.host_id,
        selectedItem.target.id,
        staged,
        true
      );
      onShowToast(
        outcome.instant_dedup_hit
          ? t("drawer.installDedupHit", { pkg: outcome.package_name ?? "APK" })
          : t("drawer.installSuccess", {
              pkg: outcome.package_name ?? "APK",
              detail: outcome.detail,
            })
      );
      const list = await remoteApi
        .listRemoteApps(selectedItem.host.host_id, selectedItem.target.id)
        .catch(() => []);
      setRemoteApps(list.slice(0, 16));
    } catch (e) {
      onShowToast(String(e));
    } finally {
      setApkInstalling(false);
    }
  };

  const userTitle = account?.signed_in
    ? account.display_name || account.email || "KuKu"
    : privateCloud?.enabled
    ? t("hosts.privateCloudHeaderLabel")
    : t("app.signInBtn");

  return (
    <div className="kr-pro-splithome">
      <input
        ref={apkPickerRef}
        type="file"
        accept=".apk,.apks"
        style={{ display: "none" }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (f) void handlePickedApkFile(f);
        }}
      />
      {/* 1. Context-Aware 52px Top Toolbar (`SplitHomeToolbar`) */}
      <header
        className="kr-pro-home-toolbar"
        style={{ paddingLeft: isMacClient ? 78 : 16 }}
        data-tauri-drag-region
      >
        <div className="kr-pro-home-toolbar-left">
          <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
            <button
              type="button"
              className="kr-pro-tb-icon"
              title={t("proHome.toolbarBack")}
              disabled={activeSection === "devices" && paneMode === "device"}
              onClick={() => {
                if (activeSection !== "devices") {
                  onChangeSection("devices");
                } else {
                  setPaneMode("device");
                }
              }}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <polyline points="15 18 9 12 15 6" />
              </svg>
            </button>
            <button
              type="button"
              className="kr-pro-tb-icon"
              title={t("proHome.toolbarRefresh")}
              onClick={onRefreshSync}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                <polyline points="21 3 21 9 15 9" />
              </svg>
            </button>
          </div>

          {activeSection === "transfer" || activeSection === "wall" ? (
            <div className="kr-pro-tb-context-pill">
              <span style={{ fontWeight: 600 }}>
                {activeSection === "wall"
                  ? t("proHome.toolbarWall")
                  : t("proHome.toolbarTransfer")}
              </span>
              <button
                type="button"
                className="kr-pro-tb-backhome"
                onClick={() => onChangeSection("devices")}
              >
                {t("proHome.toolbarBackHome")}
              </button>
            </div>
          ) : (
            <div
              style={{ display: "inline-flex", alignItems: "center", gap: 8 }}
              data-tauri-drag-region
            >
              <KukuLogo size={22} />
              <span className="kr-pro-tb-brand" data-tauri-drag-region>
                {t("app.brand")}
              </span>
            </div>
          )}
        </div>

        <div style={{ flex: 1, height: "100%" }} data-tauri-drag-region />

        <div className="kr-pro-home-toolbar-right">
          {hasWirelessSecondDisplayTarget && onOpenWirelessSecondDisplay && (
            <button
              type="button"
              className="kr-pro-tb-action"
              title={t("secondDisplay.title")}
              onClick={() => onOpenWirelessSecondDisplay(undefined)}
            >
              <WirelessSecondDisplayIcon size={15} />
              <span>{t("secondDisplay.shortBtn")}</span>
            </button>
          )}

          <button
            type="button"
            className={`kr-pro-tb-action${activeSection === "wall" ? " active" : ""}`}
            onClick={() => onChangeSection(activeSection === "wall" ? "devices" : "wall")}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <rect x="3" y="3" width="8" height="8" rx="1.5" />
              <rect x="13" y="3" width="8" height="8" rx="1.5" />
              <rect x="3" y="13" width="8" height="8" rx="1.5" />
              <rect x="13" y="13" width="8" height="8" rx="1.5" />
            </svg>
            <span>{t("proHome.toolbarWall")}</span>
            {wallCount > 0 && <span className="kr-pro-tb-count">{wallCount}</span>}
          </button>

          <button
            type="button"
            className={`kr-pro-tb-action${activeSection === "transfer" ? " active" : ""}`}
            onClick={() => onChangeSection(activeSection === "transfer" ? "devices" : "transfer")}
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
            </svg>
            <span>{t("proHome.toolbarTransfer")}</span>
          </button>

          <button
            type="button"
            className="kr-pro-tb-icon"
            title={theme === "dark" ? t("app.themeLight") : t("app.themeDark")}
            onClick={onToggleTheme}
          >
            {theme === "dark" ? <SunIcon size={15} /> : <MoonIcon size={15} />}
          </button>

          <button
            type="button"
            className="kr-pro-tb-icon"
            title={t("proHome.toolbarHelp")}
            onClick={onOpenFeedback}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="9.5" />
              <path d="M9.3 9a2.8 2.8 0 0 1 5.3 1c0 1.8-2.6 2.3-2.6 3.8" />
              <circle cx="12" cy="17.3" r="0.8" fill="currentColor" />
            </svg>
          </button>

          {/* User Avatar 36px + Popover (`SplitHomeToolbarUserView`) */}
          <div ref={userMenuRef} style={{ position: "relative" }}>
            <button
              type="button"
              className="kr-pro-tb-user"
              onClick={() => {
                if (!account?.signed_in && !privateCloud?.enabled) {
                  onOpenAuthModal("qr");
                  return;
                }
                setUserMenuOpen((v) => !v);
              }}
            >
              <UserAvatar
                avatar={resolveEffectiveAvatar(account, localAvatar)}
                seed={account?.email || account?.device_id || userTitle}
                size={24}
                signedIn={Boolean(account?.signed_in || privateCloud?.enabled)}
                online={Boolean(account?.cloud_online || privateCloud?.enabled)}
              />
              <span className="kr-pro-tb-username">{userTitle}</span>
              {account?.signed_in && account.trust_mode === "temporary" && (
                <span className="kr-pro-temp-pill">{t("proHome.tempLoginBadge")}</span>
              )}
            </button>

            {userMenuOpen && (
              <div
                className="kr-pro-dropdown"
                style={{ right: 0, top: 42, minWidth: 224, zIndex: 45 }}
              >
                <div style={{ padding: "7px 10px 9px", borderBottom: "1px solid var(--border-subtle)" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                    <span style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                      {userTitle}
                    </span>
                    {account?.signed_in && account.trust_mode === "temporary" && (
                      <span className="kr-pro-temp-pill">{t("proHome.tempLoginBadge")}</span>
                    )}
                  </div>
                  {account?.signed_in && (
                    <div
                      style={{
                        fontSize: 11,
                        marginTop: 4,
                        lineHeight: 1.4,
                        color:
                          account.trust_mode === "temporary"
                            ? "#d97706"
                            : "var(--text-secondary)",
                      }}
                    >
                      {account.trust_mode === "temporary"
                        ? t("kuku.trustBadgeTemp", { mins: account.temp_idle_timeout_mins ?? 30 })
                        : t("kuku.trustBadgeTrusted")}
                    </div>
                  )}
                  <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 3 }}>
                    v{displayVersion}
                  </div>
                </div>
                {onOpenAvatarPicker && (
                  <button
                    type="button"
                    className="kr-pro-dropdown-item"
                    onClick={() => {
                      setUserMenuOpen(false);
                      onOpenAvatarPicker();
                    }}
                  >
                    {t("avatar.editEntryBtn")}
                  </button>
                )}
                <button
                  type="button"
                  className="kr-pro-dropdown-item"
                  onClick={() => {
                    setUserMenuOpen(false);
                    onOpenSettings();
                  }}
                >
                  {t("proHome.footerSettings")}
                </button>
                <button
                  type="button"
                  className="kr-pro-dropdown-item"
                  onClick={() => {
                    setUserMenuOpen(false);
                    onOpenFeedback();
                  }}
                >
                  {t("proHome.footerHelp")}
                </button>
                {account?.signed_in && onSignOut && (
                  <>
                    <div style={{ height: 1, background: "var(--border-subtle)", margin: "4px 0" }} />
                    <button
                      type="button"
                      className="kr-pro-dropdown-item danger"
                      onClick={() => {
                        setUserMenuOpen(false);
                        onSignOut();
                      }}
                    >
                      {t("app.signOutBtn")}
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>
      </header>

      {/* 2. Main Split Body (`248px BG_Sidebar` + Flexible Content Pane, or Full-Bleed Screen Wall) */}
      <div className="kr-pro-split-body">
        {activeSection === "wall" && transferSubView ? (
          transferSubView
        ) : (
          <>
        <aside className="kr-pro-sidebar">
          <div className="kr-pro-sidebar-search">
            <span className="kr-pro-search-ico">
              <SearchIcon size={14} />
            </span>
            <input
              className="kr-input"
              style={{ height: 32, paddingLeft: 30, fontSize: 12.5, borderRadius: 6 }}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={t("proHome.sidebarSearch")}
            />
          </div>

          <div className="kr-pro-sidebar-list kr-scroll">
            {/* Group 1: My Devices */}
            <div className="kr-pro-sec">
              <div className="kr-pro-sec-header">
                <button
                  type="button"
                  className="kr-pro-sec-toggle"
                  onClick={() =>
                    setCollapsedSec((p) => ({ ...p, my: !p.my }))
                  }
                >
                  <span>{collapsedSec.my ? "▸" : "▾"}</span>
                  <span>
                    {t("proHome.sectionMyDevices")} ({myDevices.length})
                  </span>
                </button>
                <div style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                  <button
                    type="button"
                    className="kr-pro-sec-plus"
                    title={t("mobile.groupModalTitle")}
                    onClick={() => setGroupModalOpen(true)}
                  >
                    <GroupFolderIcon size={13} />
                  </button>
                  <button
                    type="button"
                    className="kr-pro-sec-plus"
                    title={t("mobile.addDeviceBtn")}
                    onClick={onOpenAddModal}
                  >
                    +
                  </button>
                </div>
              </div>

              {customGroups.map((grp) => {
                const grpItems = filteredItems.filter((item) => {
                  const devId = item.kind === "connected" ? item.host.host_id : item.node.device_id;
                  return isDeviceInGroup(devId, grp.id);
                });
                const secKey = `custom_${grp.id}`;
                return (
                  <div key={grp.id} style={{ marginBottom: 4 }}>
                    <button
                      type="button"
                      className="kr-pro-sec-toggle"
                      style={{ padding: "4px 8px", width: "100%" }}
                      onClick={() => setCollapsedSec((p) => ({ ...p, [secKey]: !p[secKey] }))}
                    >
                      <span>{collapsedSec[secKey] ? "▸" : "▾"}</span>
                      <span>
                        {grp.name} ({grpItems.length})
                      </span>
                    </button>
                    {!collapsedSec[secKey] &&
                      grpItems.map((item) => {
                        const selected =
                          activeSection === "devices" &&
                          paneMode === "device" &&
                          selectedItem?.key === item.key;
                        return (
                          <button
                            key={`${grp.id}:${item.key}`}
                            type="button"
                            className={`kr-pro-dev-cell${selected ? " selected" : ""}`}
                            onClick={() => {
                              onChangeSection("devices");
                              setPaneMode("device");
                              setSelectedItemKey(item.key);
                            }}
                            onDoubleClick={() => handlePrimaryEnter(item, false)}
                          >
                            <PlatformBadgeIcon kind={item.platformKind} size={30} />
                            <div className="kr-pro-dev-cell-meta">
                              <div className="kr-pro-dev-cell-name">{item.title}</div>
                            </div>
                          </button>
                        );
                      })}
                  </div>
                );
              })}

              {!collapsedSec.my &&
                myDevices.map((item) => {
                  const selected =
                    activeSection === "devices" &&
                    paneMode === "device" &&
                    selectedItem?.key === item.key;
                  const isControlledSelf = item.kind === "connected" && item.controlledBySelf;
                  return (
                    <button
                      key={item.key}
                      type="button"
                      className={`kr-pro-dev-cell${selected ? " selected" : ""}${
                        isControlledSelf ? " controlled" : ""
                      }`}
                      onClick={() => {
                        onChangeSection("devices");
                        setPaneMode("device");
                        setSelectedItemKey(item.key);
                      }}
                      onDoubleClick={() => handlePrimaryEnter(item, false)}
                    >
                      <PlatformBadgeIcon kind={item.platformKind} size={32} />
                      <div className="kr-pro-dev-cell-meta">
                        <div className="kr-pro-dev-cell-name">{item.title}</div>
                        <div className="kr-pro-dev-cell-sub">
                          <span
                            className={`kr-pro-state-dot ${
                              isControlledSelf
                                ? "controlled"
                                : item.online
                                ? "online"
                                : "offline"
                            }`}
                          />
                          <span>
                            {isControlledSelf
                              ? t("proHome.statusControlledBySelf")
                              : item.kind === "cloud" && item.hostDisabled
                              ? t("proHome.statusNoHost")
                              : item.online
                              ? t("proHome.statusOnline")
                              : t("proHome.statusOffline")}
                          </span>
                        </div>
                      </div>
                    </button>
                  );
                })}
            </div>

            {/* Group 2: Virtual Devices (KuKuVM) */}
            {vmDevices.length > 0 && (
              <div className="kr-pro-sec">
                <div className="kr-pro-sec-header">
                  <button
                    type="button"
                    className="kr-pro-sec-toggle"
                    onClick={() =>
                      setCollapsedSec((p) => ({ ...p, vm: !p.vm }))
                    }
                  >
                    <span>{collapsedSec.vm ? "▸" : "▾"}</span>
                    <span>
                      {t("proHome.sectionVmDevices")} ({vmDevices.length})
                    </span>
                  </button>
                </div>

                {!collapsedSec.vm &&
                  vmDevices.map((item) => {
                    const selected =
                      activeSection === "devices" &&
                      paneMode === "device" &&
                      selectedItem?.key === item.key;
                    return (
                      <button
                        key={item.key}
                        type="button"
                        className={`kr-pro-dev-cell${selected ? " selected" : ""}`}
                        onClick={() => {
                          onChangeSection("devices");
                          setPaneMode("device");
                          setSelectedItemKey(item.key);
                        }}
                        onDoubleClick={() => handlePrimaryEnter(item, false)}
                      >
                        <PlatformBadgeIcon kind="vm" size={32} />
                        <div className="kr-pro-dev-cell-meta">
                          <div className="kr-pro-dev-cell-name">{item.title}</div>
                          <div className="kr-pro-dev-cell-sub">
                            <span
                              className={`kr-pro-state-dot ${item.online ? "online" : "offline"}`}
                            />
                            <span>
                              {item.online
                                ? t("proHome.statusOnline")
                                : t("proHome.statusOffline")}
                            </span>
                          </div>
                        </div>
                      </button>
                    );
                  })}
              </div>
            )}

            {/* Group 3: Remote Assist (`DeviceAssist`) */}
            <div className="kr-pro-sec">
              <div className="kr-pro-sec-header">
                <button
                  type="button"
                  className="kr-pro-sec-toggle"
                  onClick={() =>
                    setCollapsedSec((p) => ({ ...p, assist: !p.assist }))
                  }
                >
                  <span>{collapsedSec.assist ? "▸" : "▾"}</span>
                  <span>{t("proHome.sectionAssist")}</span>
                </button>
              </div>

              {!collapsedSec.assist && (
                <button
                  type="button"
                  className={`kr-pro-assist-nav${
                    activeSection === "devices" && paneMode === "assist" ? " selected" : ""
                  }`}
                  onClick={() => {
                    onChangeSection("devices");
                    setPaneMode("assist");
                  }}
                >
                  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" />
                    <circle cx="9" cy="7" r="4" />
                    <path d="M22 21v-2a4 4 0 0 0-3-3.87" />
                    <path d="M16 3.13a4 4 0 0 1 0 7.75" />
                  </svg>
                  <span>{t("proHome.navAssistPartner")}</span>
                  {unconnectedDiscovered.length + bookmarks.length > 0 && (
                    <span className="kr-pro-count-tag">
                      {unconnectedDiscovered.length + bookmarks.length}
                    </span>
                  )}
                </button>
              )}
            </div>
          </div>

          {/* Sidebar Bottom Pinned Actions */}
          <div className="kr-pro-sidebar-footer">
            <button type="button" className="kr-pro-footer-btn" onClick={onOpenSettings}>
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="12" cy="12" r="3" />
                <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
              </svg>
              <span>{t("proHome.footerSettings")}</span>
              {unreadNotices > 0 && (
                <span
                  style={{
                    marginLeft: "auto",
                    minWidth: 17,
                    height: 17,
                    padding: "0 5px",
                    borderRadius: 999,
                    background: "#ef4444",
                    color: "#ffffff",
                    fontSize: 10.5,
                    fontWeight: 700,
                    lineHeight: "17px",
                    textAlign: "center",
                  }}
                >
                  {unreadNotices}
                </span>
              )}
            </button>
            <button type="button" className="kr-pro-footer-btn" onClick={onOpenFeedback}>
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="12" cy="12" r="9.5" />
                <path d="M9.3 9a2.8 2.8 0 0 1 5.3 1c0 1.8-2.6 2.3-2.6 3.8" />
                <circle cx="12" cy="17.3" r="0.8" fill="currentColor" />
              </svg>
              <span>{t("proHome.footerHelp")}</span>
            </button>
          </div>
        </aside>

        {/* 3. Right Content Canvas (`NowDevice` / `DeviceAssist` / `Transfer` / `Empty`) */}
        <main className="kr-pro-content kr-scroll">
          {(activeSection === "transfer" ||
            activeSection === "apps" ||
            activeSection === "settings" ||
            activeSection === "terminal") &&
          transferSubView ? (
            transferSubView
          ) : paneMode === "assist" ? (
            /* KuKu Pro Two-Column Remote Assist Page (`DeviceAssist`) */
            <div className="kr-pro-assist-grid">
              {/* Left Column: Assist Partner + Favorites */}
              <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
                <div className="kr-pro-card">
                  <div className="kr-pro-card-title">{t("proHome.assistPartnerTitle")}</div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 10, marginTop: 12 }}>
                    <label className="kr-pro-field">
                      <span>{t("proHome.assistPartnerIdLabel")}</span>
                      <input
                        className="kr-input"
                        value={partnerIdInput}
                        onChange={(e) => setPartnerIdInput(e.target.value)}
                        placeholder={t("proHome.assistPartnerIdPlaceholder")}
                      />
                    </label>
                    <label className="kr-pro-field">
                      <span>{t("proHome.assistVerifyCodeLabel")}</span>
                      <input
                        className="kr-input"
                        type="password"
                        value={partnerCodeInput}
                        onChange={(e) => setPartnerCodeInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && partnerIdInput.trim() && !connecting) {
                            onConnectAssistInput(partnerIdInput.trim(), partnerCodeInput.trim());
                          }
                        }}
                        placeholder={t("proHome.assistVerifyCodePlaceholder")}
                      />
                    </label>
                    <button
                      type="button"
                      className="kr-btn primary"
                      style={{ height: 38, marginTop: 4 }}
                      disabled={!partnerIdInput.trim() || connecting}
                      onClick={() =>
                        onConnectAssistInput(partnerIdInput.trim(), partnerCodeInput.trim())
                      }
                    >
                      {t("proHome.assistConnectBtn")}
                    </button>
                  </div>
                </div>

                <div className="kr-pro-card" style={{ flex: 1 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                    <span className="kr-pro-card-title">{t("proHome.assistFavoritesTitle")}</span>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 28, fontSize: 12 }}
                      disabled={scanning}
                      onClick={onScanLan}
                    >
                      {scanning ? t("hosts.scanningBtn") : t("proHome.assistScanLanBtn")}
                    </button>
                  </div>

                  {unconnectedDiscovered.length === 0 && bookmarks.length === 0 ? (
                    <div style={{ fontSize: 12.5, color: "var(--text-secondary)", marginTop: 16, lineHeight: 1.6 }}>
                      {t("proHome.assistFavoritesEmpty")}
                    </div>
                  ) : (
                    <div style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: 12 }}>
                      {unconnectedDiscovered.map((p) => (
                        <div key={p.beacon.host_id} className="kr-pro-fav-row">
                          <div style={{ minWidth: 0 }}>
                            <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                              {p.beacon.host_name}
                            </div>
                            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                              {p.addr}
                              {p.beacon.requires_pin ? ` · ${t("proHome.assistFavHasPin")}` : ""}
                            </div>
                          </div>
                          <button
                            type="button"
                            className="kr-btn primary"
                            style={{ height: 28, padding: "0 12px", fontSize: 12 }}
                            disabled={connecting}
                            onClick={() =>
                              onConnectAddr(p.beacon.host_name, p.addr, p.beacon.requires_pin)
                            }
                          >
                            {t("proHome.assistConnectBtn")}
                          </button>
                        </div>
                      ))}

                      {bookmarks.map((bm) => (
                        <div key={bm.host_id} className="kr-pro-fav-row">
                          <div style={{ minWidth: 0 }}>
                            <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                              {bm.host_name}
                            </div>
                            <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                              {bm.addr}
                              {bm.security_pin ? ` · ✓ ${t("proHome.assistFavHasPin")}` : ""}
                            </div>
                          </div>
                          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ height: 28, padding: "0 12px", fontSize: 12 }}
                              disabled={connecting}
                              onClick={() =>
                                onConnectAddr(bm.host_name, bm.addr, false, bm.security_pin)
                              }
                            >
                              {t("proHome.assistConnectBtn")}
                            </button>
                            {onRemoveBookmark && (
                              <button
                                type="button"
                                className="kr-btn danger"
                                style={{ height: 28, padding: "0 10px", fontSize: 12 }}
                                onClick={() => onRemoveBookmark(bm.host_id, bm.addr, bm.host_name)}
                              >
                                {t("hosts.deleteAction")}
                              </button>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </div>

              {/* Right Column: Allow Control of This PC (`DeviceRecipientView`) */}
              <div className="kr-pro-card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                <div className="kr-pro-card-title">{t("proHome.assistLocalTitle")}</div>

                <div className="kr-pro-local-id-box">
                  <div>
                    <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                      {t("proHome.assistLocalIdLabel")}
                    </div>
                    <div
                      style={{
                        fontSize: 22,
                        fontWeight: 700,
                        letterSpacing: "0.04em",
                        fontVariantNumeric: "tabular-nums",
                        color: "var(--text-strong)",
                        marginTop: 4,
                      }}
                    >
                      {formattedLocalPeerCode}
                    </div>
                    {!localPeerCodeRaw && (
                      <div style={{ fontSize: 11, color: "var(--text-secondary)", marginTop: 4 }}>
                        {t("proHome.assistNeedPrivateOrLogin")}
                      </div>
                    )}
                  </div>
                  <button
                    type="button"
                    className="kr-btn"
                    onClick={() => {
                      const codeTxt = agentHostStatus?.dynamic_token
                        ? ` | ${t("proHome.assistDynCodeLabel")}: ${agentHostStatus.dynamic_token}`
                        : "";
                      const shareTxt = `${t("proHome.assistLocalIdLabel")}: ${
                        localPeerCodeRaw || agentHostStatus?.host_name || ""
                      }${codeTxt}`;
                      void navigator.clipboard?.writeText(shareTxt).catch(() => {});
                      onShowToast(t("proHome.assistCopiedToast"));
                    }}
                  >
                    {t("proHome.assistCopyShareBtn")}
                  </button>
                </div>

                <div className="kr-pro-local-id-box">
                  <div>
                    <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                      {t("proHome.assistDynCodeLabel")}
                    </div>
                    <div
                      style={{
                        fontSize: 17,
                        fontWeight: 700,
                        fontVariantNumeric: "tabular-nums",
                        color: "var(--text-strong)",
                        marginTop: 4,
                      }}
                    >
                      {agentHostStatus?.dynamic_token
                        ? agentHostStatus.dynamic_token
                        : (agentHostStatus?.has_custom_password ?? agentHostStatus?.has_static_pin)
                        ? t("proHome.assistStaticPinActive")
                        : "— — — —"}
                    </div>
                    {Boolean(
                      agentHostStatus?.dynamic_token &&
                        (agentHostStatus?.has_custom_password ?? agentHostStatus?.has_static_pin)
                    ) && (
                      <div style={{ fontSize: 11, color: "var(--online-text)", marginTop: 2 }}>
                        {t("proHome.assistDualCredentialSub")}
                      </div>
                    )}
                  </div>
                  <button type="button" className="kr-btn" onClick={onOpenSettings}>
                    {t("proHome.footerSettings")}
                  </button>
                </div>

                {agentHostStatus?.supported && (
                  <button
                    type="button"
                    className={`kr-btn ${agentHostStatus.listening ? "danger" : "primary"}`}
                    style={{ height: 38 }}
                    onClick={() => onToggleLocalHosting(!agentHostStatus.listening)}
                  >
                    {agentHostStatus.listening
                      ? t("proHome.assistStopAllowBtn")
                      : t("proHome.assistAllowBtn")}
                  </button>
                )}

                <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.55 }}>
                  {agentHostStatus?.listening
                    ? t("proHome.assistWaitingHint")
                    : t("proHome.assistPausedHint")}
                </div>
              </div>
            </div>
          ) : selectedItem ? (
            /* KuKu Pro Selected Device Detail Page (`NowDevice`: Wallpaper + Hero Card + Toolbar + Quick Launch + Controlling Card) */
            (() => {
              const thumbUrl =
                selectedItem.kind === "connected"
                  ? thumbnails[`${selectedItem.host.host_id}:${selectedItem.target.id}`]
                  : undefined;
              const resTuple =
                selectedItem.kind === "connected"
                  ? selectedItem.target.resolution
                  : selectedItem.target?.resolution ?? [1920, 1080];
              const fpsVal =
                selectedItem.kind === "connected"
                  ? selectedItem.target.refresh_rate
                  : selectedItem.target?.refresh_rate ?? 60;
              const osLabel =
                selectedItem.kind === "connected"
                  ? selectedItem.host.host_platform
                  : selectedItem.node.os_platform;
              const isVm = selectedItem.platformKind === "vm";
              const isDesktop =
                selectedItem.platformKind === "windows" ||
                selectedItem.platformKind === "macos" ||
                selectedItem.platformKind === "linux";
              const onWall =
                selectedItem.kind === "connected"
                  ? isDeviceOnScreenWall(
                      wallPinnedItems,
                      selectedItem.host.host_id,
                      selectedItem.target.id
                    )
                  : isDeviceOnScreenWall(
                      wallPinnedItems,
                      selectedItem.node.device_id,
                      selectedItem.target?.id ?? "primary"
                    );

              return (
                <div className="kr-pro-nowdevice">
                  {/* Wallpaper Surface + Hero Device Card (`NowDeviceDesktopView`) */}
                  <div className="kr-pro-wallpaper-stage">
                    {thumbUrl && (
                      <div className="kr-pro-wallpaper-bg" aria-hidden="true">
                        <img
                          src={thumbUrl}
                          alt=""
                          aria-hidden="true"
                          className="kr-pro-wallpaper-blur"
                        />
                      </div>
                    )}
                    <div className="kr-pro-hero-card">
                      <div style={{ display: "flex", alignItems: "center", gap: 14, minWidth: 0 }}>
                        <PlatformBadgeIcon kind={selectedItem.platformKind} size={44} />
                        <div style={{ minWidth: 0 }}>
                          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                            <span className="kr-pro-hero-title">{selectedItem.title}</span>
                            <span
                              className={`kr-pro-hero-pill ${
                                selectedItem.online ? "online" : "offline"
                              }`}
                            >
                              {selectedItem.online
                                ? t("proHome.statusOnline")
                                : t("proHome.statusOffline")}
                            </span>
                          </div>
                          <div className="kr-pro-hero-specs">
                            <span>{osLabel}</span>
                            <span>·</span>
                            <span>
                              {resTuple[0]}×{resTuple[1]} · {fpsVal}Hz
                            </span>
                            {selectedItem.kind === "connected" && (
                              <>
                                <span>·</span>
                                <span>
                                  {selectedItem.host.transport_kind === "direct_p2p"
                                    ? t("hosts.pathDirectP2p")
                                    : selectedItem.host.transport_kind === "self_hosted_relay"
                                    ? t("hosts.pathSelfHosted")
                                    : t("hosts.pathOfficialRelay")}
                                  {selectedItem.host.rtt_ms > 0
                                    ? ` (${selectedItem.host.rtt_ms}ms)`
                                    : ""}
                                </span>
                              </>
                            )}
                          </div>
                        </div>
                      </div>

                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                        <button
                          type="button"
                          className="kr-btn primary"
                          style={{ height: 38, padding: "0 20px", fontSize: 13.5 }}
                          disabled={
                            (!selectedItem.online && !isVm) ||
                            (selectedItem.kind === "cloud" && selectedItem.hostDisabled) ||
                            connecting
                          }
                          onClick={() => handlePrimaryEnter(selectedItem, false)}
                        >
                          {isVm && !selectedItem.online
                            ? t("proHome.bootVmBtn")
                            : (selectedItem.kind === "connected" &&
                                (selectedItem.target.capabilities.node_kind === "linux_server" ||
                                  selectedItem.target.resolution[0] === 0)) ||
                              (selectedItem.kind === "cloud" &&
                                selectedItem.node.node_kind === "linux_server")
                            ? t("terminal.enterTerminalBtn")
                            : isDesktop
                            ? t("proHome.enterDesktopBtn")
                            : t("proHome.enterPhoneBtn")}
                        </button>
                      </div>
                    </div>

                    {/* Horizontal Tool Bar (`NowDeviceToolBarView`) */}
                    <div className="kr-pro-device-toolbar">
                      {(isDesktop ||
                        (selectedItem.kind === "connected" &&
                          Boolean(selectedItem.target.capabilities.terminal))) && (
                        <button
                          type="button"
                          className="kr-pro-tool-btn"
                          disabled={
                            connecting ||
                            !selectedItem.online ||
                            (selectedItem.kind === "cloud" && selectedItem.hostDisabled)
                          }
                          onClick={() => {
                            if (selectedItem.kind === "connected") {
                              onOpenTerminalForTarget(
                                selectedItem.host.host_id,
                                selectedItem.target.id
                              );
                            } else if (selectedItem.online && !selectedItem.hostDisabled) {
                              onEnterCloudTarget(
                                selectedItem.node,
                                selectedItem.target?.id ?? "primary",
                                "terminal"
                              );
                            }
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
                            <polyline points="4 17 10 11 4 5" />
                            <line x1="12" y1="19" x2="20" y2="19" />
                          </svg>
                          <span>{t("terminal.toolRemoteTerminal")}</span>
                        </button>
                      )}

                      {isDesktop &&
                        onOpenWirelessSecondDisplay &&
                        (selectedItem.kind === "connected"
                          ? isDesktopTargetSecondDisplayEligible(selectedItem.target)
                          : isMeshNodeSecondDisplayEligible(selectedItem.node)) && (
                          <button
                            type="button"
                            className="kr-pro-tool-btn"
                            disabled={
                              !selectedItem.online ||
                              (selectedItem.kind === "cloud" && selectedItem.hostDisabled)
                            }
                            onClick={() =>
                              onOpenWirelessSecondDisplay(
                                selectedItem.kind === "connected"
                                  ? selectedItem.host.host_id
                                  : selectedItem.node.device_id
                              )
                            }
                          >
                            <WirelessSecondDisplayIcon size={16} />
                            <span>{t("secondDisplay.shortBtn")}</span>
                          </button>
                        )}

                      <button
                        type="button"
                        className="kr-pro-tool-btn"
                        disabled={!selectedItem.online}
                        onClick={() => {
                          if (selectedItem.kind === "connected") {
                            onOpenTransferForTarget(
                              selectedItem.host.host_id,
                              selectedItem.target.id
                            );
                          } else if (selectedItem.online && !selectedItem.hostDisabled) {
                            onEnterCloudTarget(
                              selectedItem.node,
                              selectedItem.target?.id ?? "display-0",
                              "transfer"
                            );
                          }
                        }}
                      >
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
                        </svg>
                        <span>{t("proHome.toolFileTransfer")}</span>
                      </button>

                      <button
                        type="button"
                        className="kr-pro-tool-btn"
                        disabled={
                          !selectedItem.online ||
                          (selectedItem.kind === "cloud" && selectedItem.hostDisabled)
                        }
                        onClick={() => handlePrimaryEnter(selectedItem, true)}
                      >
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z" />
                          <circle cx="12" cy="12" r="3" />
                        </svg>
                        <span>{t("proHome.toolViewMode")}</span>
                      </button>

                      <button
                        type="button"
                        className={`kr-pro-tool-btn${onWall ? " selected" : ""}`}
                        onClick={() => {
                          if (selectedItem.kind === "connected") {
                            onToggleWallPin({
                              hostId: selectedItem.host.host_id,
                              targetId: selectedItem.target.id,
                              label: selectedItem.title,
                              platform: selectedItem.host.host_platform,
                              nodeKind: selectedItem.target.capabilities.node_kind,
                              savedAddr: selectedItem.host.addr || null,
                            });
                          } else {
                            onToggleWallPin({
                              hostId: selectedItem.node.device_id,
                              targetId: selectedItem.target?.id ?? "primary",
                              label: selectedItem.title,
                              platform: selectedItem.node.os_platform,
                              nodeKind: selectedItem.node.node_kind,
                              savedAddr: selectedItem.node.lan_addrs[0]
                                ? `${selectedItem.node.lan_addrs[0]}:${selectedItem.node.krp_port}`
                                : null,
                            });
                          }
                        }}
                      >
                        <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                          <rect x="3" y="3" width="8" height="8" rx="1.5" />
                          <rect x="13" y="3" width="8" height="8" rx="1.5" />
                          <rect x="3" y="13" width="8" height="8" rx="1.5" />
                          <rect x="13" y="13" width="8" height="8" rx="1.5" />
                        </svg>
                        <span>
                          {onWall ? t("proHome.toolOnScreenWall") : t("proHome.toolMultiScreen")}
                        </span>
                      </button>

                      {selectedAndroidCapable && (
                        <button
                          type="button"
                          className="kr-pro-tool-btn"
                          disabled={selectedItem.kind !== "connected" || apkInstalling}
                          onClick={() => void handleInstallApkQuick()}
                        >
                          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                            <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                            <polyline points="7 10 12 15 17 10" />
                            <line x1="12" y1="15" x2="12" y2="3" />
                          </svg>
                          <span>{t("proHome.toolInstallApk")}</span>
                        </button>
                      )}

                      {isVm &&
                        selectedItem.kind === "connected" &&
                        selectedItem.target.capabilities.android?.supports_vm_lifecycle && (
                          <button
                            type="button"
                            className="kr-pro-tool-btn"
                            onClick={() =>
                              onControlTarget(
                                selectedItem.host.host_id,
                                selectedItem.target.id,
                                selectedItem.online ? "stop" : "start"
                              )
                            }
                          >
                            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
                              <path d="M18.36 6.64a9 9 0 1 1-12.73 0" />
                              <line x1="12" y1="2" x2="12" y2="12" />
                            </svg>
                            <span>
                              {selectedItem.online
                                ? t("proHome.stopVmBtn")
                                : t("proHome.bootVmBtn")}
                            </span>
                          </button>
                        )}

                      <button
                        type="button"
                        className="kr-pro-tool-btn"
                        onClick={() => {
                          if (selectedItem.kind === "connected") {
                            onRefreshHostTargets(selectedItem.host.host_id);
                          } else {
                            onRefreshSync();
                          }
                        }}
                      >
                        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                          <polyline points="21 3 21 9 15 9" />
                        </svg>
                        <span>{t("proHome.toolRefresh")}</span>
                      </button>

                      {selectedItem.kind === "connected" && (
                        <div ref={moreMenuRef} style={{ position: "relative", zIndex: 32 }}>
                          <button
                            type="button"
                            className={`kr-pro-tool-btn${moreMenuOpen ? " selected" : ""}`}
                            onClick={() => setMoreMenuOpen((v) => !v)}
                          >
                            <span>⋯ {t("proHome.toolMore")}</span>
                          </button>

                          {moreMenuOpen && (
                            <div
                              className="kr-pro-dropdown"
                              style={{ right: 0, top: 40, minWidth: 176, zIndex: 50 }}
                            >
                              <button
                                type="button"
                                className="kr-pro-dropdown-item"
                                onClick={() => {
                                  setMoreMenuOpen(false);
                                  handlePrimaryEnter(selectedItem, false);
                                }}
                              >
                                {t("proHome.moreEnterDesktop")}
                              </button>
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
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  </div>

                  {/* Quick Launch Section (`NowDeviceAppListView`) */}
                  <div className="kr-pro-section-block">
                    <div className="kr-pro-section-head">
                      <span>
                        {selectedAndroidCapable
                          ? t("proHome.quickLaunchTitle")
                          : t("proHome.quickLaunchDisplaysTitle")}
                      </span>
                      {selectedAndroidCapable && selectedItem.kind === "connected" && (
                        <div style={{ display: "flex", gap: 8 }}>
                          <button
                            type="button"
                            className="kr-btn"
                            style={{ height: 28, fontSize: 12 }}
                            disabled={loadingApps}
                            onClick={() => {
                              setLoadingApps(true);
                              void remoteApi
                                .listRemoteApps(
                                  selectedItem.host.host_id,
                                  selectedItem.target.id
                                )
                                .then((l) => setRemoteApps(l.slice(0, 16)))
                                .finally(() => setLoadingApps(false));
                            }}
                          >
                            {t("proHome.quickLaunchRefresh")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            style={{ height: 28, fontSize: 12 }}
                            disabled={apkInstalling}
                            onClick={() => void handleInstallApkQuick()}
                          >
                            + {t("proHome.quickLaunchAddApk")}
                          </button>
                        </div>
                      )}
                    </div>

                    {selectedAndroidCapable ? (
                      selectedItem.kind === "connected" && remoteApps.length > 0 ? (
                        <div className="kr-pro-app-grid">
                          {remoteApps.map((app) => (
                            <div
                              key={app.package_name}
                              className="kr-pro-app-tile"
                              onClick={() => {
                                void remoteApi
                                  .launchRemoteApp(
                                    selectedItem.host.host_id,
                                    selectedItem.target.id,
                                    app.package_name,
                                    true,
                                    null
                                  )
                                  .then(() =>
                                    onEnterVmControl(
                                      selectedItem.host.host_id,
                                      selectedItem.target,
                                      false
                                    )
                                  )
                                  .catch((e) => onShowToast(String(e)));
                              }}
                            >
                              {app.icon_data_url ? (
                                <img
                                  src={app.icon_data_url}
                                  alt={app.label}
                                  style={{ width: 38, height: 38, borderRadius: 9 }}
                                />
                              ) : (
                                <KukuLogo size={38} />
                              )}
                              <span className="kr-pro-app-name">{app.label}</span>
                            </div>
                          ))}
                          <button
                            type="button"
                            className="kr-pro-app-tile add"
                            onClick={() => void handleInstallApkQuick()}
                          >
                            <span style={{ fontSize: 22, lineHeight: 1 }}>+</span>
                            <span className="kr-pro-app-name">
                              {t("proHome.quickLaunchAddApk")}
                            </span>
                          </button>
                        </div>
                      ) : (
                        <div className="kr-pro-empty-inline">
                          {loadingApps ? t("drawer.loadingApps") : t("proHome.quickLaunchEmpty")}
                        </div>
                      )
                    ) : (
                      /* Desktop Displays Grid (`显示屏 1`, `显示屏 2`, etc.) */
                      <div className="kr-pro-display-grid">
                        {(selectedItem.kind === "connected"
                          ? selectedItem.host.targets
                          : selectedItem.node.targets.length > 0
                          ? selectedItem.node.targets
                          : ([
                              {
                                id: "display-0",
                                name: selectedItem.title,
                                status: selectedItem.online ? "online" : "stopped",
                                resolution: [1920, 1080] as [number, number],
                                refresh_rate: 60,
                                android_api: null,
                                capabilities: {
                                  node_kind: "windows_desktop",
                                  media: {
                                    codecs: ["h264"],
                                    supports_yuv444: false,
                                    supports_audio_capture: false,
                                    max_refresh_rate: 60,
                                  },
                                  input: {
                                    multitouch_slots: 0,
                                    hid_keyboard: true,
                                    gamepad: true,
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
                            ] as RemoteTargetSummary[])
                        ).map((disp, idx) => (
                          <div
                            key={disp.id}
                            className="kr-pro-display-card"
                            onClick={() => {
                              if (selectedItem.kind === "connected") {
                                onEnterVmControl(selectedItem.host.host_id, disp, false);
                              } else if (selectedItem.online && !selectedItem.hostDisabled) {
                                onEnterCloudTarget(selectedItem.node, disp.id, "window", false);
                              }
                            }}
                          >
                            <PlatformBadgeIcon kind={selectedItem.platformKind} size={34} />
                            <div style={{ flex: 1, minWidth: 0 }}>
                              <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                                {t("stage.proDisplayTabLabel", {
                                  index: idx + 1,
                                  host: selectedItem.title,
                                })}
                              </div>
                              <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                                {disp.resolution[0]}×{disp.resolution[1]} · {disp.refresh_rate}Hz
                              </div>
                            </div>
                            <span style={{ fontSize: 12, color: "var(--accent)", fontWeight: 600 }}>
                              {t("proHome.enterDesktopBtn")} ›
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>

                  {/* Being-Controlled Status Card (`NowDeviceControllingListView`, §4.4) */}
                  {(agentHostStatus?.active_controllers?.length ?? 0) > 0 && (
                    <div className="kr-pro-controlling-card">
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <span className="kr-pro-state-dot controlled" />
                          <span style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                            {t("proHome.controllingBadge")} ·{" "}
                            {t("proHome.controllingCountDesc", {
                              count: agentHostStatus!.active_controllers!.length,
                            })}
                          </span>
                        </div>
                        <button
                          type="button"
                          className="kr-btn danger"
                          style={{ height: 30, fontSize: 12 }}
                          onClick={onDisconnectAllControllers}
                        >
                          {t("proHome.controllingDisconnectAll")}
                        </button>
                      </div>

                      <div style={{ display: "flex", flexDirection: "column", gap: 6, marginTop: 10 }}>
                        {agentHostStatus!.active_controllers!.map((ctrl) => (
                          <div key={ctrl.session_id} className="kr-pro-ctrl-row">
                            <span style={{ fontWeight: 600, color: "var(--text-strong)" }}>
                              {ctrl.client_name} ({ctrl.client_platform})
                            </span>
                            <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                              {account?.signed_in
                                ? t("proHome.controllingSameAccount")
                                : t("proHome.controllingExternal")}
                              {" · "}
                              {t("proHome.controllingDuration", {
                                time: formatDurationShort(ctrl.connected_at_ms, nowTickMs),
                              })}
                            </span>
                          </div>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              );
            })()
          ) : (
            /* KuKu Pro Clean Empty State (`DeviceEmptyViewController`) */
            <div className="kr-pro-empty-state">
              {(agentHostStatus?.active_controllers?.length ?? 0) > 0 && (
                <div className="kr-pro-controlling-card" style={{ width: "100%", maxWidth: 620, marginBottom: 18 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <span className="kr-pro-state-dot controlled" />
                      <span style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                        {t("proHome.controllingBadge")} ·{" "}
                        {t("proHome.controllingCountDesc", {
                          count: agentHostStatus!.active_controllers!.length,
                        })}
                      </span>
                    </div>
                    <button
                      type="button"
                      className="kr-btn danger"
                      style={{ height: 30, fontSize: 12 }}
                      onClick={onDisconnectAllControllers}
                    >
                      {t("proHome.controllingDisconnectAll")}
                    </button>
                  </div>
                </div>
              )}
              <div className="kr-pro-empty-icon">
                <KukuLogo size={56} />
              </div>
              <div style={{ fontSize: 18, fontWeight: 600, color: "var(--text-strong)" }}>
                {t("proHome.emptyTitle")}
              </div>
              <div
                style={{
                  fontSize: 13,
                  color: "var(--text-secondary)",
                  maxWidth: 380,
                  lineHeight: 1.65,
                  textAlign: "center",
                }}
              >
                {t("proHome.emptyDesc")}
              </div>
              <div style={{ display: "flex", alignItems: "center", gap: 10, marginTop: 6 }}>
                {!account?.signed_in && (
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ height: 38, padding: "0 22px" }}
                    onClick={() => onOpenAuthModal("qr")}
                  >
                    {t("proHome.emptyLoginBtn")}
                  </button>
                )}
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 38, padding: "0 18px" }}
                  onClick={() => setPaneMode("assist")}
                >
                  {t("proHome.emptyHowToAdd")}
                </button>
              </div>
            </div>
          )}
        </main>
          </>
        )}
      </div>

      {pendingConnect && pendingConnect.dest === "window" && (
        <div
          style={{
            position: "fixed",
            bottom: 20,
            right: 20,
            zIndex: 80,
            width: 320,
            padding: "14px 16px",
            borderRadius: 14,
            background: "var(--bg-elevated)",
            border: "1px solid var(--border-strong)",
            boxShadow: "var(--shadow-lg)",
            display: "flex",
            flexDirection: "column",
            gap: 10,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
            <div style={{ minWidth: 0 }}>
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
                {pendingConnect.label}
              </div>
              <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2 }}>
                {t("stage.fastConnectingHint")}
              </div>
            </div>
            {onCancelPendingConnect && (
              <button
                type="button"
                className="kr-btn"
                style={{ height: 28, padding: "0 10px", fontSize: 11.5, flexShrink: 0 }}
                onClick={onCancelPendingConnect}
              >
                {t("stage.cancelConnectBtn")}
              </button>
            )}
          </div>
          <div className="kr-stage-progress-track" style={{ width: "100%" }}>
            <div className="kr-stage-progress-fill" />
          </div>
        </div>
      )}

      <DeviceGroupManagerModal
        open={groupModalOpen}
        onClose={() => setGroupModalOpen(false)}
        t={t}
        groups={customGroups}
        devices={assignableDevices}
        isDeviceInGroup={isDeviceInGroup}
        onCreateGroup={createGroup}
        onRenameGroup={renameGroup}
        onDeleteGroup={deleteGroup}
        onToggleDeviceInGroup={toggleDeviceInGroup}
      />
    </div>
  );
}
