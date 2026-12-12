import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { copyTextSafe, remoteApi } from "../api/remote";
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
import { GroupFolderIcon, KukuLogo, SearchIcon, WirelessSecondDisplayIcon } from "./Icons";
import {
  resolveHostTransportSummary,
  resolveIncomingControllerTransport,
} from "../utils/lanTransport";
import { isDesktopTargetSecondDisplayEligible, isMeshNodeSecondDisplayEligible } from "./WirelessSecondDisplayModal";
import {
  BentoDeviceHomeView,
  WorkbenchDeviceManagerView,
  WorkbenchPlatformTile,
  WorkbenchToolboxView,
  type WorkbenchDeviceItem,
  type WorkbenchPlatformKind,
} from "./BentoDeviceWorkbench";
import { ThemeToolbarPopoverButton } from "../theme/ThemePalettePopover";
import type { ThemePreferencesV2 } from "../theme/themeEngine";
import {
  formatRelativeOfflineAgo,
  type DeviceUserMetaMap,
} from "../utils/deviceMetadata";

export interface DesktopSplitHomeProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  language?: string;
  theme: "dark" | "light";
  onToggleTheme: () => void;
  themePrefs: ThemePreferencesV2;
  onChangeThemePrefs: (next: ThemePreferencesV2) => void;
  deviceMetaMap: DeviceUserMetaMap;
  onSetDeviceRemark: (deviceId: string, remark: string) => void;
  onToggleDeviceFavorite: (deviceId: string) => void;
  onOpenChangelog?: () => void;
  onOpenAnnouncements?: () => void;
  onStartControlWithRecording?: (hostId: string, target: RemoteTargetSummary) => void;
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
  onSaveDeviceName?: (deviceName: string | null) => void;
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
  onUpdateHostPreferences?: (opts: {
    rememberHostingState?: boolean;
    launchAtLogin?: boolean;
    closeToTray?: boolean;
    silentAutostart?: boolean;
    lanOnlyMode?: boolean;
    guardBannerMode?: string;
  }) => void;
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

type SidebarItem = WorkbenchDeviceItem;

function detectPlatformKind(
  osPlatform: string,
  nodeKind?: string | null,
  isVm = false,
  displayName = ""
): WorkbenchPlatformKind {
  if (isVm || nodeKind === "kuku_vm_instance") return "vm";
  const p = `${osPlatform} ${displayName}`.toLowerCase();
  if (p.includes("kuku web") || p.includes("(edge)") || p.includes("(chrome)") || p.includes("(safari)")) {
    return "web";
  }
  if (p.includes("iphone") || p.includes("ipad") || p.includes("ios")) {
    return "ios";
  }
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
  kind: WorkbenchPlatformKind;
  size?: number;
}) {
  return <WorkbenchPlatformTile kind={kind} size={size} />;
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
    language = "zh-CN",
    themePrefs,
    onChangeThemePrefs,
    deviceMetaMap,
    onSetDeviceRemark,
    onToggleDeviceFavorite,
    onOpenChangelog,
    onOpenAnnouncements,
    onStartControlWithRecording,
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
    onSaveDeviceName,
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
    onUpdateHostPreferences,
    localAvatar = "",
    onOpenAvatarPicker,
    hasWirelessSecondDisplayTarget = false,
    onOpenWirelessSecondDisplay,
  } = props;

  const isMacClient =
    typeof navigator !== "undefined" && /macintosh|mac os x/i.test(navigator.userAgent);

  const [paneMode, setPaneMode] = useState<"device" | "manager" | "assist" | "toolbox">("device");
  const [mgrRemarkModal, setMgrRemarkModal] = useState<{
    deviceId: string;
    rawTitle: string;
    draft: string;
  } | null>(null);
  const [editingSelfName, setEditingSelfName] = useState(false);
  const [selfNameDraft, setSelfNameDraft] = useState("");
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
    const intervalMs = (agentHostStatus?.active_controllers?.length ?? 0) > 0 ? 1000 : 30_000;
    const id = window.setInterval(() => setNowTickMs(Date.now()), intervalMs);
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
          const devId = `${h.host_id}:${tg.id}`;
          const meta = deviceMetaMap[devId] ?? deviceMetaMap[h.host_id];
          const rawTitle = tg.name || h.host_name;
          out.push({
            key: `dev:${h.host_id}:${tg.id}`,
            deviceId: devId,
            group: "vm",
            kind: "connected",
            host: h,
            target: tg,
            platformKind: "vm",
            rawTitle,
            displayTitle: meta?.remark || rawTitle,
            remark: meta?.remark,
            favorite: Boolean(meta?.favorite),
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
        const meta = deviceMetaMap[h.host_id];
        out.push({
          key: `dev:${h.host_id}:primary`,
          deviceId: h.host_id,
          group: "my",
          kind: "connected",
          host: h,
          target: primary,
          platformKind: detectPlatformKind(
            h.host_platform,
            primary.capabilities.node_kind,
            false,
            h.host_name
          ),
          rawTitle: h.host_name,
          displayTitle: meta?.remark || h.host_name,
          remark: meta?.remark,
          favorite: Boolean(meta?.favorite),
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
          const devId = `${n.device_id}:${tg.id}`;
          const meta = deviceMetaMap[devId] ?? deviceMetaMap[n.device_id];
          const rawTitle = tg.name || n.display_name;
          out.push({
            key: `dev:${n.device_id}:${tg.id}`,
            deviceId: devId,
            group: "vm",
            kind: "cloud",
            node: n,
            target: tg,
            platformKind: "vm",
            rawTitle,
            displayTitle: meta?.remark || rawTitle,
            remark: meta?.remark,
            favorite: Boolean(meta?.favorite),
            online: n.online && (tg.status === "running" || tg.status === "online"),
            hostDisabled: false,
            lastSeenMs: n.last_seen_ms,
          });
        }
      } else {
        const pKind = detectPlatformKind(n.os_platform, n.node_kind, vmHost, n.display_name);
        const meta = deviceMetaMap[n.device_id];
        out.push({
          key: `dev:${n.device_id}:primary`,
          deviceId: n.device_id,
          group: vmHost ? "vm" : "my",
          kind: "cloud",
          node: n,
          target: n.targets[0] ?? null,
          platformKind: pKind,
          rawTitle: n.display_name,
          displayTitle: meta?.remark || n.display_name,
          remark: meta?.remark,
          favorite: Boolean(meta?.favorite),
          online: n.online,
          hostDisabled: n.online && n.krp_port <= 0 && pKind !== "vm",
          lastSeenMs: n.last_seen_ms,
        });
      }
    }

    return out;
  }, [hosts, cloudNodes, selfDeviceId, account?.device_id, deviceMetaMap]);

  const filteredItems = useMemo(
    () =>
      sidebarItems.filter((item) => {
        if (!q) return true;
        const ipTxt =
          item.kind === "connected"
            ? item.host.addr
            : item.node.lan_addrs.join(" ");
        return (
          item.displayTitle.toLowerCase().includes(q) ||
          item.rawTitle.toLowerCase().includes(q) ||
          ipTxt.toLowerCase().includes(q)
        );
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
        list.push({ id, name: item.displayTitle });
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
      {/* 1. Unified 54px Top Workbench Header (`6-Slot Primary Tabs` + `Global Utility Cluster`) */}
      <header
        className="kr-pro-home-toolbar"
        style={{ paddingLeft: isMacClient ? 78 : 16, height: 54 }}
        data-tauri-drag-region
      >
        <div
          className="kr-pro-home-toolbar-left"
          style={{ gap: 18, minWidth: 0 }}
          data-tauri-drag-region
        >
          <div
            style={{ display: "inline-flex", alignItems: "center", gap: 8, flexShrink: 0 }}
            data-tauri-drag-region
          >
            <KukuLogo size={24} />
            <span className="kr-pro-tb-brand" data-tauri-drag-region>
              {t("app.brand")}
            </span>
          </div>

          <nav className="kr-wb-nav-tabs" aria-label="Primary Navigation">
            {/* Tab 1: Home */}
            <button
              type="button"
              className={`kr-wb-nav-tab${
                activeSection === "devices" && paneMode === "device" ? " active" : ""
              }`}
              onClick={() => {
                onChangeSection("devices");
                setPaneMode("device");
              }}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.95" strokeLinecap="round" strokeLinejoin="round">
                <path d="M3 9.5L12 3l9 6.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1V9.5z" />
              </svg>
              <span>{t("bento.navHome")}</span>
            </button>

            {/* Tab 2: Device Management */}
            <button
              type="button"
              className={`kr-wb-nav-tab${
                activeSection === "devices" && paneMode === "manager" ? " active" : ""
              }`}
              onClick={() => {
                onChangeSection("devices");
                setPaneMode("manager");
              }}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="2" y="4" width="20" height="13" rx="2" />
                <line x1="8" y1="20" x2="16" y2="20" />
                <line x1="12" y1="17" x2="12" y2="20" />
              </svg>
              <span>{t("bento.navDeviceMgr")}</span>
            </button>

            {/* Tab 3: Remote Connect (Assist) */}
            <button
              type="button"
              className={`kr-wb-nav-tab${
                activeSection === "devices" && paneMode === "assist" ? " active" : ""
              }`}
              onClick={() => {
                onChangeSection("devices");
                setPaneMode("assist");
              }}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="3" y="4" width="18" height="12" rx="2" />
                <path d="M8 20h8" />
                <path d="M10 10h4" />
              </svg>
              <span>{t("bento.navRemoteConnect")}</span>
            </button>

            {/* Tab 4: File Transfer */}
            <button
              type="button"
              className={`kr-wb-nav-tab${activeSection === "transfer" ? " active" : ""}`}
              onClick={() =>
                onChangeSection(activeSection === "transfer" ? "devices" : "transfer")
              }
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
              </svg>
              <span>{t("proHome.toolbarTransfer")}</span>
            </button>

            {/* Tab 5: Screen Wall */}
            <button
              type="button"
              className={`kr-wb-nav-tab${activeSection === "wall" ? " active" : ""}`}
              onClick={() => onChangeSection(activeSection === "wall" ? "devices" : "wall")}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="3" y="3" width="8" height="8" rx="1.5" />
                <rect x="13" y="3" width="8" height="8" rx="1.5" />
                <rect x="3" y="13" width="8" height="8" rx="1.5" />
                <rect x="13" y="13" width="8" height="8" rx="1.5" />
              </svg>
              <span>{t("proHome.toolbarWall")}</span>
              {wallCount > 0 && <span className="kr-wb-nav-badge">{wallCount}</span>}
            </button>

            {/* Tab 6: Toolbox */}
            <button
              type="button"
              className={`kr-wb-nav-tab${
                activeSection === "terminal" ||
                (activeSection === "devices" && paneMode === "toolbox")
                  ? " active"
                  : ""
              }`}
              onClick={() => {
                onChangeSection("devices");
                setPaneMode("toolbox");
              }}
            >
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <rect x="2" y="7" width="20" height="14" rx="2" />
                <path d="M16 7V5a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v2" />
                <line x1="12" y1="12" x2="12" y2="16" />
                <line x1="10" y1="14" x2="14" y2="14" />
              </svg>
              <span>{t("bento.navToolbox")}</span>
            </button>
          </nav>
        </div>

        <div style={{ flex: 1, height: "100%", minWidth: 12 }} data-tauri-drag-region />

        <div className="kr-pro-home-toolbar-right">
          {/* Custom Theme & Palette Popover */}
          <ThemeToolbarPopoverButton
            t={t}
            prefs={themePrefs}
            onChangePrefs={onChangeThemePrefs}
          />

          {/* Official Notifications Bell */}
          <button
            type="button"
            className="kr-pro-tb-icon"
            style={{ position: "relative" }}
            title={t("proHome.menuAnnouncements")}
            onClick={() => {
              if (onOpenAnnouncements) {
                onOpenAnnouncements();
              } else {
                onOpenSettings();
              }
            }}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
              <path d="M18 8A6 6 0 0 0 6 8c0 7-3 9-3 9h18s-3-2-3-9" />
              <path d="M13.73 21a2 2 0 0 1-3.46 0" />
            </svg>
            {unreadNotices > 0 && (
              <span
                style={{
                  position: "absolute",
                  top: 5,
                  right: 5,
                  width: 7,
                  height: 7,
                  borderRadius: 999,
                  background: "#ef4444",
                  border: "1.5px solid var(--bg-chrome)",
                }}
              />
            )}
          </button>

          {/* Help & Feedback */}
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

          {/* Settings Gear */}
          <button
            type="button"
            className={`kr-pro-tb-icon${activeSection === "settings" ? " active" : ""}`}
            title={t("proHome.footerSettings")}
            onClick={onOpenSettings}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="3" />
              <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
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
                            onContextMenu={(e) => {
                              e.preventDefault();
                              setMgrRemarkModal({
                                deviceId: item.deviceId,
                                rawTitle: item.rawTitle,
                                draft: item.remark ?? "",
                              });
                            }}
                            onDoubleClick={() => handlePrimaryEnter(item, false)}
                          >
                            <PlatformBadgeIcon kind={item.platformKind} size={30} />
                            <div className="kr-pro-dev-cell-meta">
                              <div className="kr-pro-dev-cell-name">{item.displayTitle}</div>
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
                  const offlineAgo = !item.online
                    ? formatRelativeOfflineAgo(item.lastSeenMs, nowTickMs, t)
                    : "";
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
                      onContextMenu={(e) => {
                        e.preventDefault();
                        setMgrRemarkModal({
                          deviceId: item.deviceId,
                          rawTitle: item.rawTitle,
                          draft: item.remark ?? "",
                        });
                      }}
                      onDoubleClick={() => handlePrimaryEnter(item, false)}
                    >
                      <PlatformBadgeIcon kind={item.platformKind} size={32} />
                      <div className="kr-pro-dev-cell-meta">
                        <div
                          className="kr-pro-dev-cell-name"
                          style={{ display: "flex", alignItems: "center", gap: 4 }}
                        >
                          <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {item.displayTitle}
                          </span>
                          {item.favorite && (
                            <span style={{ color: "#f59e0b", fontSize: 11, flexShrink: 0 }}>★</span>
                          )}
                        </div>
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
                              ? `${t("proHome.statusOnline")} · ${t("bento.deviceConnectedTag")}`
                              : item.kind === "cloud" && item.hostDisabled
                              ? t("proHome.statusNoHost")
                              : item.online
                              ? t("proHome.statusOnline")
                              : offlineAgo
                              ? `${t("proHome.statusOffline")} · ${offlineAgo}`
                              : t("proHome.statusOffline")}
                          </span>
                          {item.kind === "connected" && (() => {
                            const chip = resolveHostTransportSummary(t, item.host, {
                              compact: true,
                            });
                            return (
                              <span
                                className={`kr-pro-transport-chip ${chip.tone}`}
                                style={{ height: 16, fontSize: 10, padding: "0 5px", marginLeft: 4 }}
                              >
                                {chip.shortLabel}
                              </span>
                            );
                          })()}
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
                        onContextMenu={(e) => {
                          e.preventDefault();
                          setMgrRemarkModal({
                            deviceId: item.deviceId,
                            rawTitle: item.rawTitle,
                            draft: item.remark ?? "",
                          });
                        }}
                        onDoubleClick={() => handlePrimaryEnter(item, false)}
                      >
                        <PlatformBadgeIcon kind="vm" size={32} />
                        <div className="kr-pro-dev-cell-meta">
                          <div className="kr-pro-dev-cell-name">{item.displayTitle}</div>
                          <div className="kr-pro-dev-cell-sub">
                            <span
                              className={`kr-pro-state-dot ${item.online ? "online" : "offline"}`}
                            />
                            <span>
                              {item.online
                                ? t("proHome.statusOnline")
                                : t("proHome.statusOffline")}
                            </span>
                            {item.kind === "connected" && (() => {
                              const chip = resolveHostTransportSummary(t, item.host, {
                                compact: true,
                              });
                              return (
                                <span
                                  className={`kr-pro-transport-chip ${chip.tone}`}
                                  style={{ height: 16, fontSize: 10, padding: "0 5px", marginLeft: 4 }}
                                >
                                  {chip.shortLabel}
                                </span>
                              );
                            })()}
                          </div>
                        </div>
                      </button>
                    );
                  })}
              </div>
            )}

          </div>
        </aside>

        {/* 3. Right Content Canvas (`BentoHome` / `DeviceManager` / `RemoteAssist` / `Toolbox` / `Transfer` / `Empty`) */}
        <main className="kr-pro-content kr-scroll">
          {(activeSection === "transfer" ||
            activeSection === "apps" ||
            activeSection === "settings" ||
            activeSection === "terminal") &&
          transferSubView ? (
            transferSubView
          ) : paneMode === "manager" ? (
            <WorkbenchDeviceManagerView
              t={t}
              items={filteredItems}
              nowMs={nowTickMs}
              onSelectAndGoHome={(key) => {
                setSelectedItemKey(key);
                setPaneMode("device");
              }}
              onPrimaryEnter={(item) => handlePrimaryEnter(item, false)}
              onOpenTransfer={(item) => {
                if (item.kind === "connected") {
                  onOpenTransferForTarget(item.host.host_id, item.target.id);
                } else if (item.online && !item.hostDisabled) {
                  onEnterCloudTarget(item.node, item.target?.id ?? "display-0", "transfer");
                }
              }}
              onOpenAddModal={onOpenAddModal}
              onOpenGroupModal={() => setGroupModalOpen(true)}
              onToggleFavorite={onToggleDeviceFavorite}
              onSetRemark={(deviceId, currentRemark, rawTitle) =>
                setMgrRemarkModal({ deviceId, rawTitle, draft: currentRemark })
              }
            />
          ) : paneMode === "toolbox" ? (
            <WorkbenchToolboxView
              t={t}
              selectedItem={selectedItem}
              hasSecondDisplay={hasWirelessSecondDisplayTarget}
              onOpenTerminal={() => {
                if (!selectedItem) return;
                if (selectedItem.kind === "connected") {
                  onOpenTerminalForTarget(selectedItem.host.host_id, selectedItem.target.id);
                } else if (selectedItem.online && !selectedItem.hostDisabled) {
                  onEnterCloudTarget(
                    selectedItem.node,
                    selectedItem.target?.id ?? "primary",
                    "terminal"
                  );
                }
              }}
              onOpenTransfer={() => onChangeSection("transfer")}
              onOpenWall={() => onChangeSection("wall")}
              onOpenSecondDisplay={() => onOpenWirelessSecondDisplay?.(selectedItem?.deviceId)}
              onInstallApk={() => void handleInstallApkQuick()}
              onOpenSettings={onOpenSettings}
            />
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
                      {unconnectedDiscovered.map((p) => {
                        const peerRemark = deviceMetaMap[p.beacon.host_id]?.remark?.trim();
                        const peerDisplay = peerRemark || p.beacon.host_name;
                        return (
                          <div key={p.beacon.host_id} className="kr-pro-fav-row">
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                                {peerDisplay}
                              </div>
                              <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                                {p.addr}
                                {p.beacon.requires_pin ? ` · ${t("proHome.assistFavHasPin")}` : ""}
                              </div>
                            </div>
                            <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                              <button
                                type="button"
                                className="kr-btn"
                                style={{ height: 28, padding: "0 10px", fontSize: 12 }}
                                onClick={() =>
                                  setMgrRemarkModal({
                                    deviceId: p.beacon.host_id,
                                    rawTitle: p.beacon.host_name,
                                    draft: peerRemark ?? "",
                                  })
                                }
                              >
                                {t("bento.remarkBtn")}
                              </button>
                              <button
                                type="button"
                                className="kr-btn primary"
                                style={{ height: 28, padding: "0 12px", fontSize: 12 }}
                                disabled={connecting}
                                onClick={() =>
                                  onConnectAddr(peerDisplay, p.addr, p.beacon.requires_pin)
                                }
                              >
                                {t("proHome.assistConnectBtn")}
                              </button>
                            </div>
                          </div>
                        );
                      })}

                      {bookmarks.map((bm) => {
                        const bmRemark = deviceMetaMap[bm.host_id]?.remark?.trim();
                        const bmDisplay = bmRemark || bm.host_name;
                        return (
                          <div key={bm.host_id} className="kr-pro-fav-row">
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 13, fontWeight: 600, color: "var(--text-strong)" }}>
                                {bmDisplay}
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
                                style={{ height: 28, padding: "0 10px", fontSize: 12 }}
                                onClick={() =>
                                  setMgrRemarkModal({
                                    deviceId: bm.host_id,
                                    rawTitle: bm.host_name,
                                    draft: bmRemark ?? "",
                                  })
                                }
                              >
                                {t("bento.remarkBtn")}
                              </button>
                              <button
                                type="button"
                                className="kr-btn"
                                style={{ height: 28, padding: "0 12px", fontSize: 12 }}
                                disabled={connecting}
                                onClick={() =>
                                  onConnectAddr(bmDisplay, bm.addr, false, bm.security_pin)
                                }
                              >
                                {t("proHome.assistConnectBtn")}
                              </button>
                              {onRemoveBookmark && (
                                <button
                                  type="button"
                                  className="kr-btn danger"
                                  style={{ height: 28, padding: "0 10px", fontSize: 12 }}
                                  onClick={() => onRemoveBookmark(bm.host_id, bm.addr, bmDisplay)}
                                >
                                  {t("hosts.deleteAction")}
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>
              </div>

              {/* Right Column: Allow Control of This PC (`DeviceRecipientView`) */}
              <div className="kr-pro-card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                <div className="kr-pro-card-title">{t("proHome.assistLocalTitle")}</div>

                {onSaveDeviceName && (
                  <div className="kr-pro-local-id-box" style={{ gap: 10 }}>
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                        {t("kuku.deviceNameLabel")}
                      </div>
                      {editingSelfName ? (
                        <div style={{ display: "flex", gap: 6, marginTop: 6 }}>
                          <input
                            className="kr-input"
                            autoFocus
                            maxLength={48}
                            style={{ flex: 1, minWidth: 0, height: 32, fontSize: 13 }}
                            value={selfNameDraft}
                            placeholder={agentHostStatus?.host_name || t("kuku.deviceNamePlaceholder")}
                            onChange={(e) => setSelfNameDraft(e.target.value)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") {
                                onSaveDeviceName(selfNameDraft.trim() || null);
                                setEditingSelfName(false);
                              } else if (e.key === "Escape") {
                                setEditingSelfName(false);
                              }
                            }}
                          />
                          <button
                            type="button"
                            className="kr-btn primary"
                            style={{ height: 32, padding: "0 12px", fontSize: 12 }}
                            onClick={() => {
                              onSaveDeviceName(selfNameDraft.trim() || null);
                              setEditingSelfName(false);
                            }}
                          >
                            {t("kuku.deviceNameSaveBtn")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            style={{ height: 32, padding: "0 10px", fontSize: 12 }}
                            onClick={() => setEditingSelfName(false)}
                          >
                            {t("bento.cancelBtn")}
                          </button>
                        </div>
                      ) : (
                        <div
                          style={{
                            fontSize: 15,
                            fontWeight: 700,
                            color: "var(--text-strong)",
                            marginTop: 4,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                        >
                          {agentHostStatus?.host_name || account?.display_name || "—"}
                        </div>
                      )}
                    </div>
                    {!editingSelfName && (
                      <button
                        type="button"
                        className="kr-btn"
                        onClick={() => {
                          setSelfNameDraft(agentHostStatus?.host_name ?? "");
                          setEditingSelfName(true);
                        }}
                      >
                        {t("bento.remarkBtn")}
                      </button>
                    )}
                  </div>
                )}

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

                {(() => {
                  const lanPort = agentHostStatus?.krp_port || 17582;
                  const lanIps = (agentHostStatus?.local_lan_ips ?? []).filter((ip) =>
                    Boolean(ip && ip.trim())
                  );
                  const primaryLanAddr = lanIps.length > 0 ? `${lanIps[0]}:${lanPort}` : "";
                  const extraLanAddrs =
                    lanIps.length > 1
                      ? lanIps
                          .slice(1)
                          .map((ip) => `${ip}:${lanPort}`)
                          .join(" / ")
                      : "";
                  const hostNameStr = agentHostStatus?.host_name?.trim() || "";
                  if (!primaryLanAddr && !hostNameStr) return null;
                  const copyTarget =
                    primaryLanAddr || (hostNameStr ? `${hostNameStr}:${lanPort}` : "");
                  return (
                    <div className="kr-pro-local-id-box" style={{ gap: 10 }}>
                      <div style={{ flex: 1, minWidth: 0 }}>
                        <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                          {t("kuku.lanDirectInfoLabel")}
                        </div>
                        <div
                          style={{
                            fontSize: 13,
                            fontWeight: 600,
                            fontVariantNumeric: "tabular-nums",
                            color: "var(--text-strong)",
                            marginTop: 4,
                            wordBreak: "break-all",
                          }}
                        >
                          {primaryLanAddr && hostNameStr
                            ? t("kuku.lanDirectInfoValue", {
                                addr: primaryLanAddr,
                                host: hostNameStr,
                              })
                            : primaryLanAddr
                            ? primaryLanAddr
                            : t("kuku.lanDirectHostOnlyValue", {
                                host: hostNameStr,
                                port: lanPort,
                              })}
                        </div>
                        {extraLanAddrs && (
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--text-secondary)",
                              marginTop: 2,
                              wordBreak: "break-all",
                            }}
                          >
                            {extraLanAddrs}
                          </div>
                        )}
                      </div>
                      {copyTarget && (
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ flexShrink: 0 }}
                          onClick={() => {
                            void copyTextSafe(copyTarget);
                            onShowToast(t("kuku.lanDirectCopiedToast"));
                          }}
                        >
                          {t("kuku.lanDirectCopyBtn")}
                        </button>
                      )}
                    </div>
                  );
                })()}

                {agentHostStatus?.supported && (
                  <label
                    className="kr-pro-local-id-box"
                    style={{
                      gap: 12,
                      cursor: "pointer",
                      alignItems: "center",
                    }}
                  >
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div
                        style={{
                          fontSize: 12.5,
                          fontWeight: 600,
                          color: "var(--text-strong)",
                        }}
                      >
                        {t("kuku.lanOnlyModeTitle")}
                      </div>
                      <div
                        style={{
                          fontSize: 11,
                          color: "var(--text-secondary)",
                          marginTop: 2,
                          lineHeight: 1.45,
                        }}
                      >
                        {t("kuku.lanOnlyModeDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={Boolean(agentHostStatus.lan_only_mode)}
                      onChange={(e) => {
                        const next = e.target.checked;
                        if (onUpdateHostPreferences) {
                          onUpdateHostPreferences({ lanOnlyMode: next });
                        } else {
                          void remoteApi.setAgentHostPreferences({ lanOnlyMode: next });
                        }
                      }}
                    />
                  </label>
                )}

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

              const toggleSelectedWallPin = () => {
                if (selectedItem.kind === "connected") {
                  onToggleWallPin({
                    hostId: selectedItem.host.host_id,
                    targetId: selectedItem.target.id,
                    label: selectedItem.displayTitle,
                    platform: selectedItem.host.host_platform,
                    nodeKind: selectedItem.target.capabilities.node_kind,
                    savedAddr: selectedItem.host.addr || null,
                  });
                } else {
                  onToggleWallPin({
                    hostId: selectedItem.node.device_id,
                    targetId: selectedItem.target?.id ?? "primary",
                    label: selectedItem.displayTitle,
                    platform: selectedItem.node.os_platform,
                    nodeKind: selectedItem.node.node_kind,
                    savedAddr: selectedItem.node.lan_addrs[0]
                      ? `${selectedItem.node.lan_addrs[0]}:${selectedItem.node.krp_port}`
                      : null,
                  });
                }
              };

              if (themePrefs.homeLayout !== "classic") {
                return (
                  <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                    <BentoDeviceHomeView
                      t={t}
                      language={language}
                      displayVersion={displayVersion}
                      selectedItem={selectedItem}
                      allItems={sidebarItems}
                      deviceMetaMap={deviceMetaMap}
                      thumbnails={thumbnails}
                      onWall={onWall}
                      connecting={connecting}
                      nowMs={nowTickMs}
                      remoteApps={remoteApps}
                      loadingApps={loadingApps}
                      apkInstalling={apkInstalling}
                      onSelectDevice={(key) => setSelectedItemKey(key)}
                      onJumpToDeviceManager={() => setPaneMode("manager")}
                      onPrimaryEnter={(item, viewOnly) => handlePrimaryEnter(item, viewOnly)}
                      onEnterDisplayTarget={(item, disp) => {
                        if (item.kind === "connected") {
                          onEnterVmControl(item.host.host_id, disp, false);
                        } else if (item.online && !item.hostDisabled) {
                          onEnterCloudTarget(item.node, disp.id, "window", false);
                        }
                      }}
                      onToggleWallPin={toggleSelectedWallPin}
                      onOpenTransfer={(item) => {
                        if (item.kind === "connected") {
                          onOpenTransferForTarget(item.host.host_id, item.target.id);
                        } else if (item.online && !item.hostDisabled) {
                          onEnterCloudTarget(
                            item.node,
                            item.target?.id ?? "display-0",
                            "transfer"
                          );
                        }
                      }}
                      onOpenTerminal={(item) => {
                        if (item.kind === "connected") {
                          onOpenTerminalForTarget(item.host.host_id, item.target.id);
                        } else if (item.online && !item.hostDisabled) {
                          onEnterCloudTarget(
                            item.node,
                            item.target?.id ?? "primary",
                            "terminal"
                          );
                        }
                      }}
                      onRefreshDevice={(item) => {
                        if (item.kind === "connected") {
                          onRefreshHostTargets(item.host.host_id);
                        } else {
                          onRefreshSync();
                        }
                      }}
                      onDisconnectHost={onDisconnectHost}
                      onControlTarget={onControlTarget}
                      onInstallApkQuick={() => void handleInstallApkQuick()}
                      onLaunchAndroidApp={(hostId, target, pkg) => {
                        void remoteApi
                          .launchRemoteApp(hostId, target.id, pkg, true, null)
                          .then(() => onEnterVmControl(hostId, target, false))
                          .catch((e) => onShowToast(String(e)));
                      }}
                      onOpenWirelessSecondDisplay={onOpenWirelessSecondDisplay}
                      onSetDeviceRemark={onSetDeviceRemark}
                      onToggleDeviceFavorite={onToggleDeviceFavorite}
                      onOpenChangelogModal={() => {
                        if (onOpenChangelog) {
                          onOpenChangelog();
                        } else {
                          onOpenFeedback();
                        }
                      }}
                      onOpenFaqFeedbackModal={onOpenFeedback}
                      onShowToast={onShowToast}
                      onStartControlWithRecording={
                        onStartControlWithRecording
                          ? (item) => {
                              if (item.kind === "connected") {
                                onStartControlWithRecording(item.host.host_id, item.target);
                              } else {
                                handlePrimaryEnter(item, false);
                              }
                            }
                          : undefined
                      }
                    />

                    {(agentHostStatus?.active_controllers?.length ?? 0) > 0 && (
                      <div className="kr-pro-controlling-card" style={{ maxWidth: 1340, margin: "0 auto", width: "100%" }}>
                        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                            <span className="kr-pro-state-dot controlled" />
                            <span style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                              {t("proHome.controllingBadge")} ·{" "}
                              {t("proHome.controllingCountDesc", {
                                count: agentHostStatus!.active_controllers!.length,
                              })}
                            </span>
                            {(() => {
                              const primaryCtrl = agentHostStatus!.active_controllers![0];
                              if (!primaryCtrl) return null;
                              const chip = resolveIncomingControllerTransport(t, primaryCtrl);
                              return (
                                <span className={`kr-pro-transport-chip ${chip.tone}`}>
                                  {chip.label}
                                </span>
                              );
                            })()}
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
                  </div>
                );
              }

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
                          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                            <span className="kr-pro-hero-title">{selectedItem.displayTitle}</span>
                            {selectedItem.remark && selectedItem.remark !== selectedItem.rawTitle && (
                              <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                                ({selectedItem.rawTitle})
                              </span>
                            )}
                            <button
                              type="button"
                              className="kr-btn"
                              title={t("bento.remarkModalTitle")}
                              aria-label={t("bento.remarkBtn")}
                              style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11.5, gap: 4 }}
                              onClick={() =>
                                setMgrRemarkModal({
                                  deviceId: selectedItem.deviceId,
                                  rawTitle: selectedItem.rawTitle,
                                  draft: selectedItem.remark ?? "",
                                })
                              }
                            >
                              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                                <path d="M12 20h9" />
                                <path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z" />
                              </svg>
                              <span>{t("bento.remarkBtn")}</span>
                            </button>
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
                            {selectedItem.kind === "connected" && (() => {
                              const chip = resolveHostTransportSummary(t, selectedItem.host, {
                                compact: false,
                                includeRtt: true,
                              });
                              return (
                                <>
                                  <span>·</span>
                                  <span className={`kr-pro-transport-chip ${chip.tone}`}>
                                    {chip.label}
                                  </span>
                                </>
                              );
                            })()}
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
                        onClick={toggleSelectedWallPin}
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
                        onClick={() =>
                          setMgrRemarkModal({
                            deviceId: selectedItem.deviceId,
                            rawTitle: selectedItem.rawTitle,
                            draft: selectedItem.remark ?? "",
                          })
                        }
                      >
                        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                          <path d="M12 20h9" />
                          <path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z" />
                        </svg>
                        <span>{t("bento.remarkBtn")}</span>
                      </button>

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
                                name: selectedItem.displayTitle,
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
                                {disp.id === "desktop-all"
                                  ? `${t("stage.allDisplaysTab")} · ${selectedItem.displayTitle}`
                                  : t("stage.proDisplayTabLabel", {
                                      index: idx + 1,
                                      host: selectedItem.displayTitle,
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
                        {agentHostStatus!.active_controllers!.map((ctrl) => {
                          const ctrlChip = resolveIncomingControllerTransport(t, ctrl);
                          return (
                            <div key={ctrl.session_id} className="kr-pro-ctrl-row">
                              <span style={{ display: "inline-flex", alignItems: "center", gap: 6, fontWeight: 600, color: "var(--text-strong)" }}>
                                <span>{ctrl.client_name} ({ctrl.client_platform})</span>
                                <span className={`kr-pro-transport-chip ${ctrlChip.tone}`}>
                                  {ctrlChip.label}
                                </span>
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
                          );
                        })}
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

      {mgrRemarkModal && (
        <div
          className="kr-modal-backdrop"
          onClick={() => setMgrRemarkModal(null)}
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
              {mgrRemarkModal.rawTitle}
            </div>
            <input
              className="kr-input"
              autoFocus
              maxLength={48}
              value={mgrRemarkModal.draft}
              placeholder={t("bento.remarkPlaceholder")}
              style={{ marginTop: 12 }}
              onChange={(e) =>
                setMgrRemarkModal((p) => (p ? { ...p, draft: e.target.value } : null))
              }
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  onSetDeviceRemark(mgrRemarkModal.deviceId, mgrRemarkModal.draft);
                  setMgrRemarkModal(null);
                }
              }}
            />
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, marginTop: 14 }}>
              <div>
                {(mgrRemarkModal.draft.trim() || deviceMetaMap[mgrRemarkModal.deviceId]?.remark) && (
                  <button
                    type="button"
                    className="kr-btn"
                    onClick={() => {
                      onSetDeviceRemark(mgrRemarkModal.deviceId, "");
                      setMgrRemarkModal(null);
                    }}
                  >
                    {t("bento.remarkClearBtn")}
                  </button>
                )}
              </div>
              <div style={{ display: "flex", gap: 8 }}>
                <button
                  type="button"
                  className="kr-btn"
                  onClick={() => setMgrRemarkModal(null)}
                >
                  {t("bento.cancelBtn")}
                </button>
                <button
                  type="button"
                  className="kr-btn primary"
                  onClick={() => {
                    onSetDeviceRemark(mgrRemarkModal.deviceId, mgrRemarkModal.draft);
                    setMgrRemarkModal(null);
                  }}
                >
                  {t("bento.saveBtn")}
                </button>
              </div>
            </div>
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
