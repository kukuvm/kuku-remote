import { useMemo, useState } from "react";
import { copyTextSafe, triggerHapticSafe } from "../api/remote";
import type {
  AccountSessionView,
  AgentHostStatusView,
  ConnectedHostView,
  DiscoveredPeer,
  MeshNodeSummary,
  PrivateCloudStatusView,
  RemoteTargetSummary,
  SavedHostBookmark,
  TransportPathKind,
} from "../types/remote";
import {
  DeviceGroupManagerModal,
  useCustomDeviceGroups,
  useDeviceLocalMeta,
  type AssignableDeviceSummary,
} from "../utils/deviceGroups";
import type { DeviceUserMetaMap } from "../utils/deviceMetadata";
import { isHostOnLan, resolveHostTransportSummary } from "../utils/lanTransport";
import { SwipeableDeviceRow } from "./SwipeableDeviceRow";
import {
  GroupFolderIcon,
  KukuLogo,
  MacHostIcon,
  OfflineScreenArt,
  PhoneDeviceIcon,
  RemoteAssistPlusIcon,
  SearchIcon,
  WirelessSecondDisplayIcon,
} from "./Icons";
import { isDesktopTargetSecondDisplayEligible, isMeshNodeSecondDisplayEligible } from "./WirelessSecondDisplayModal";

export type DeviceFilterKind = "all" | "vm" | "desktop" | "phone" | "history" | string;

interface DeviceDashboardProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  account: AccountSessionView | null;
  privateCloud: PrivateCloudStatusView | null;
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  discovered: DiscoveredPeer[];
  bookmarks: SavedHostBookmark[];
  thumbnails: Record<string, string>;
  agentHostStatus: AgentHostStatusView | null;
  deviceFilter: DeviceFilterKind;
  setDeviceFilter: (f: DeviceFilterKind) => void;
  searchQuery: string;
  setSearchQuery: (q: string) => void;
  collapsedGroups: Record<string, boolean>;
  toggleGroupCollapse: (groupId: string, defaultCollapsed?: boolean) => void;
  scanning: boolean;
  connecting: boolean;
  activeHostId: string | null;
  activeTargetId: string | null;
  onScanLan: () => void;
  onRefreshSync: () => void;
  onOpenAddModal: () => void;
  onOpenAuthModal: (mode: "qr" | "login" | "register" | "private") => void;
  onOpenAgentSettings: () => void;
  onEnterVmControl: (hostId: string, target: RemoteTargetSummary, viewOnly?: boolean) => void;
  onEnterCloudTarget: (
    node: MeshNodeSummary,
    targetId: string,
    dest: "window" | "transfer" | "terminal",
    viewOnly?: boolean
  ) => void;
  onSelectConnectedTarget: (
    host: ConnectedHostView,
    target: RemoteTargetSummary,
    dest: "stage" | "transfer" | "terminal",
    viewOnly?: boolean
  ) => void;
  onConnectCloudNode: (node: MeshNodeSummary, targetId?: string, viewOnly?: boolean) => void;
  onConnectAddr: (label: string, addr: string, requiresPin: boolean, savedPin?: string | null) => void;
  onPromptPasswordConnect?: (params: {
    label: string;
    meshNode?: MeshNodeSummary;
    addr?: string;
  }) => void;
  onControlTarget: (
    hostId: string,
    targetId: string,
    action: "start" | "stop" | "clone" | "blackout_on" | "blackout_off"
  ) => void;
  onRefreshHostTargets: (hostId: string) => void;
  onDisconnectHost: (hostId: string) => void;
  onRemoveCloudDevice?: (deviceId: string, lanAddrs: string[], displayName: string) => void;
  onRemoveBookmark?: (hostId: string, addr: string, label: string) => void;
  onShowToast?: (msg: string) => void;
  deviceMetaMap?: DeviceUserMetaMap;
  onSetDeviceRemark?: (deviceId: string, remark: string) => void;
  hasWirelessSecondDisplayTarget?: boolean;
  onOpenWirelessSecondDisplay?: (preferredHostId?: string) => void;
}

function isDesktopHostNode(
  targets: RemoteTargetSummary[],
  nodeKind?: string | null
): boolean {
  if (
    nodeKind === "windows_desktop" ||
    nodeKind === "mac_os_desktop" ||
    nodeKind === "linux_desktop" ||
    nodeKind === "linux_server" ||
    nodeKind === "harmony_os_desktop"
  ) {
    return true;
  }
  return targets.some(
    (tg) =>
      Boolean(tg.capabilities.desktop) ||
      tg.capabilities.node_kind === "windows_desktop" ||
      tg.capabilities.node_kind === "mac_os_desktop" ||
      tg.capabilities.node_kind === "linux_desktop" ||
      tg.capabilities.node_kind === "linux_server" ||
      tg.capabilities.node_kind === "harmony_os_desktop"
  );
}

function isVmHostNode(
  targets: RemoteTargetSummary[],
  osPlatform: string,
  nodeKind?: string | null
): boolean {
  if (isDesktopHostNode(targets, nodeKind)) return false;
  if (nodeKind === "kuku_vm_instance") return true;
  if (targets.some((tg) => tg.capabilities.node_kind === "kuku_vm_instance")) return true;
  if (targets.some((tg) => tg.capabilities.android?.supports_vm_lifecycle)) return true;
  return targets.length === 0 && osPlatform.toLowerCase().includes("mac");
}

function isDesktopPeerPlatform(osPlatform: string): boolean {
  const p = osPlatform.toLowerCase();
  return p.includes("mac") || p.includes("darwin") || p.includes("windows") || p.includes("linux");
}

function transportBadgeText(
  t: (k: string) => string,
  kind: TransportPathKind,
  rttMs: number,
  onlyRtt = false,
  isLan = false
): string {
  const ms = Math.max(1, rttMs);
  if (onlyRtt) {
    return `${ms}ms`;
  }
  const lbl =
    kind === "self_hosted_relay"
      ? t("hosts.pathSelfHosted")
      : kind === "official_relay"
      ? t("hosts.pathOfficialRelay")
      : isLan
      ? t("hosts.pathLanDirect")
      : t("hosts.pathDirectP2p");
  return `${lbl} · ${ms}ms`;
}

export function DeviceDashboard(props: DeviceDashboardProps) {
  const {
    t,
    isMobile,
    account,
    privateCloud,
    hosts,
    cloudNodes,
    discovered,
    bookmarks,
    thumbnails,
    agentHostStatus,
    deviceFilter,
    setDeviceFilter,
    searchQuery,
    setSearchQuery,
    collapsedGroups,
    toggleGroupCollapse,
    scanning: _scanning,
    connecting,
    activeHostId,
    activeTargetId,
    onScanLan: _onScanLan,
    onRefreshSync,
    onOpenAddModal,
    onOpenAuthModal,
    onOpenAgentSettings,
    onEnterVmControl,
    onEnterCloudTarget,
    onSelectConnectedTarget,
    onConnectCloudNode,
    onConnectAddr,
    onPromptPasswordConnect,
    onControlTarget,
    onRefreshHostTargets,
    onDisconnectHost,
    onRemoveCloudDevice,
    onRemoveBookmark,
    onShowToast,
    deviceMetaMap,
    onSetDeviceRemark,
    hasWirelessSecondDisplayTarget = false,
    onOpenWirelessSecondDisplay,
  } = props;

  type MobileDeviceSheetTarget =
    | { kind: "connected"; host: ConnectedHostView; target: RemoteTargetSummary; isDesktop: boolean }
    | { kind: "cloud"; node: MeshNodeSummary; isDesktop: boolean }
    | { kind: "discovered"; peer: DiscoveredPeer; isDesktop: boolean }
    | { kind: "bookmark"; bookmark: SavedHostBookmark };

  const [mobileDetail, setMobileDetail] = useState<MobileDeviceSheetTarget | null>(null);
  const [sheetDeleteConfirm, setSheetDeleteConfirm] = useState(false);
  const [aliasDraft, setAliasDraft] = useState("");
  const [swipedRowKey, setSwipedRowKey] = useState<string | null>(null);
  const [deletingRowKey, setDeletingRowKey] = useState<string | null>(null);
  const [groupModalOpen, setGroupModalOpen] = useState(false);
  const {
    groups: customGroups,
    createGroup,
    renameGroup,
    deleteGroup,
    toggleDeviceInGroup,
    isDeviceInGroup,
  } = useCustomDeviceGroups();
  const {
    aliases: deviceAliases,
    hiddenKeys: hiddenDeviceKeys,
    setAlias: saveAlias,
    hideDevice: hideLanDevice,
    clearHiddenDevices,
  } = useDeviceLocalMeta();

  const resolveDisplayName = (key: string, original: string) => {
    const cloudRemark = deviceMetaMap?.[key]?.remark?.trim();
    if (cloudRemark) return cloudRemark;
    const aliased = deviceAliases[key]?.trim();
    return aliased || original;
  };

  const openManageSheet = (target: MobileDeviceSheetTarget, promptDelete = false) => {
    const devKey =
      target.kind === "connected"
        ? target.host.host_id
        : target.kind === "cloud"
        ? target.node.device_id
        : target.kind === "discovered"
        ? target.peer.beacon.host_id
        : target.bookmark.host_id;
    setAliasDraft(deviceMetaMap?.[devKey]?.remark ?? deviceAliases[devKey] ?? "");
    setSheetDeleteConfirm(promptDelete);
    setMobileDetail(target);
  };

  const executeAnimatedDelete = (target: MobileDeviceSheetTarget) => {
    const rowKey =
      target.kind === "connected"
        ? `conn:${target.host.host_id}`
        : target.kind === "cloud"
        ? `cloud:${target.node.device_id}`
        : target.kind === "discovered"
        ? `lan:${target.peer.beacon.host_id}`
        : `bm:${target.bookmark.host_id}`;
    setMobileDetail(null);
    setSheetDeleteConfirm(false);
    setDeletingRowKey(rowKey);
    window.setTimeout(() => {
      setDeletingRowKey((cur) => (cur === rowKey ? null : cur));
      if (target.kind === "connected") {
        onDisconnectHost(target.host.host_id);
      } else if (target.kind === "cloud") {
        onRemoveCloudDevice?.(
          target.node.device_id,
          target.node.lan_addrs ?? [],
          resolveDisplayName(target.node.device_id, target.node.display_name)
        );
      } else if (target.kind === "discovered") {
        hideLanDevice(target.peer.beacon.host_id);
        onShowToast?.(
          t("hosts.deviceRemovedToast", {
            name: resolveDisplayName(target.peer.beacon.host_id, target.peer.beacon.host_name),
          })
        );
      } else {
        onRemoveBookmark?.(
          target.bookmark.host_id,
          target.bookmark.addr,
          resolveDisplayName(target.bookmark.host_id, target.bookmark.host_name)
        );
      }
    }, 220);
  };

  const selfDeviceId =
    agentHostStatus?.host_id || account?.device_id || privateCloud?.device_id || "";
  const q = searchQuery.trim().toLowerCase();
  const liveHosts = hosts.filter(
    (h) => h.connected && (!selfDeviceId || h.host_id !== selfDeviceId)
  );
  const connectedIds = new Set(liveHosts.map((h) => h.host_id));
  const cloudNodeIds = new Set(
    cloudNodes.map((n) => n.device_id)
  );
  const discoveredById = new Map(discovered.map((p) => [p.beacon.host_id, p]));

  // Merge connected hosts + unconnected Cloud Mesh nodes cleanly without duplicates
  type HostBucket = "vm" | "desktop" | "phone";
  type UnifiedHostGroup =
    | { kind: "connected"; host: ConnectedHostView; bucket: HostBucket }
    | { kind: "cloud"; node: MeshNodeSummary; bucket: HostBucket };

  const classifyBucket = (
    targets: RemoteTargetSummary[],
    osPlatform: string,
    nodeKind?: string | null,
    krpPort = 1
  ): HostBucket => {
    if (isDesktopHostNode(targets, nodeKind)) return "desktop";
    if (krpPort <= 0 && isDesktopPeerPlatform(osPlatform)) return "desktop";
    if (isVmHostNode(targets, osPlatform, nodeKind)) return "vm";
    return "phone";
  };

  const allHostEntries: UnifiedHostGroup[] = [
    ...liveHosts.map((host) => ({
      kind: "connected" as const,
      host,
      bucket: classifyBucket(host.targets, host.host_platform, undefined, 1),
    })),
    ...cloudNodes
      .filter(
        (n) =>
          !connectedIds.has(n.device_id) &&
          (!selfDeviceId || n.device_id !== selfDeviceId) &&
          n.device_id !== account?.device_id &&
          (n.krp_port > 0 ||
            isDesktopHostNode(n.targets, n.node_kind) ||
            isDesktopPeerPlatform(n.os_platform))
      )
      .map((node) => ({
        kind: "cloud" as const,
        node,
        bucket: classifyBucket(node.targets, node.os_platform, node.node_kind, node.krp_port),
      })),
  ];

  const vmHostEntries = allHostEntries.filter((e) => e.bucket === "vm");
  const desktopHostEntries = allHostEntries.filter((e) => e.bucket === "desktop");
  const phoneHostEntries = allHostEntries.filter((e) => e.bucket === "phone");

  const hiddenKeySet = useMemo(() => new Set(hiddenDeviceKeys), [hiddenDeviceKeys]);
  const unconnectedDiscovered = discovered.filter(
    (p) =>
      (!selfDeviceId || p.beacon.host_id !== selfDeviceId) &&
      !connectedIds.has(p.beacon.host_id) &&
      !cloudNodeIds.has(p.beacon.host_id) &&
      !hiddenKeySet.has(p.beacon.host_id)
  );
  const unconnectedBookmarks = bookmarks.filter(
    (bm) => (!selfDeviceId || bm.host_id !== selfDeviceId) && !connectedIds.has(bm.host_id)
  );

  const totalVms = vmHostEntries.reduce(
    (acc, e) => acc + (e.kind === "connected" ? e.host.targets.length : e.node.targets.length),
    0
  );
  const totalDesktops = desktopHostEntries.length;
  const totalPhones =
    phoneHostEntries.length +
    unconnectedDiscovered.filter((d) => !isDesktopPeerPlatform(d.beacon.platform)).length;
  const totalDevices =
    totalVms +
    totalDesktops +
    phoneHostEntries.length +
    unconnectedDiscovered.length +
    unconnectedBookmarks.length;
  const onlineDevices =
    vmHostEntries.reduce((acc, e) => {
      if (e.kind === "connected") {
        return acc + e.host.targets.filter((tg) => tg.status === "running" || tg.status === "online").length;
      }
      return acc + (e.node.online ? Math.max(e.node.targets.length, 1) : 0);
    }, 0) +
    desktopHostEntries.filter((e) => e.kind === "connected" || e.node.online).length +
    phoneHostEntries.filter((e) => e.kind === "connected" || e.node.online).length +
    unconnectedDiscovered.length;

  const matchesQuery = (text: string) => !q || text.toLowerCase().includes(q);

  const isCustomGroupFilter =
    deviceFilter.startsWith("grp_") && customGroups.some((g) => g.id === deviceFilter);
  const effectiveFilter =
    deviceFilter.startsWith("grp_") && !isCustomGroupFilter ? "all" : deviceFilter;

  const matchesGroupFilter = (deviceId: string) =>
    !isCustomGroupFilter || isDeviceInGroup(deviceId, effectiveFilter);

  const assignableDevices = useMemo<AssignableDeviceSummary[]>(() => {
    const seen = new Set<string>();
    const list: AssignableDeviceSummary[] = [];
    for (const entry of allHostEntries) {
      const id = entry.kind === "connected" ? entry.host.host_id : entry.node.device_id;
      const name = entry.kind === "connected" ? entry.host.host_name : entry.node.display_name;
      const sub = entry.kind === "connected" ? entry.host.host_platform : entry.node.os_platform;
      if (!seen.has(id)) {
        seen.add(id);
        list.push({ id, name, subtitle: sub });
      }
    }
    for (const p of unconnectedDiscovered) {
      if (!seen.has(p.beacon.host_id)) {
        seen.add(p.beacon.host_id);
        list.push({ id: p.beacon.host_id, name: p.beacon.host_name, subtitle: p.addr });
      }
    }
    for (const bm of unconnectedBookmarks) {
      if (!seen.has(bm.host_id)) {
        seen.add(bm.host_id);
        list.push({ id: bm.host_id, name: bm.host_name, subtitle: bm.addr });
      }
    }
    return list;
  }, [allHostEntries, unconnectedDiscovered, unconnectedBookmarks]);

  const showVmSection =
    effectiveFilter === "all" || effectiveFilter === "vm" || isCustomGroupFilter;
  const showDesktopSection =
    effectiveFilter === "all" || effectiveFilter === "desktop" || isCustomGroupFilter;
  const showPhoneSection =
    effectiveFilter === "all" || effectiveFilter === "phone" || isCustomGroupFilter;
  const showHistorySection =
    effectiveFilter === "all" || effectiveFilter === "history" || isCustomGroupFilter;

  return (
    <div className="kr-devices-layout">
      {/* Desktop Middle Filter Column (matches Desktop prototype) */}
      <aside className="kr-filter-col">
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", padding: "0 6px 8px" }}>
            <span style={{ fontSize: 16, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("mobile.filterTitle")}
            </span>
            <button
              type="button"
              className="kr-btn"
              style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5 }}
              onClick={() => setGroupModalOpen(true)}
            >
              <GroupFolderIcon size={13} />
              <span>{t("mobile.groupEditBtn")}</span>
            </button>
          </div>

          <button
            className={`kr-filter-btn ${effectiveFilter === "all" ? "active" : ""}`}
            onClick={() => setDeviceFilter("all")}
          >
            <span style={{ fontSize: 13.5, fontWeight: 600 }}>{t("mobile.filterAll")}</span>
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("mobile.filterAllSub", { total: totalDevices, online: onlineDevices })}
            </span>
          </button>

          {customGroups.map((grp) => {
            const grpCount = assignableDevices.filter((d) => isDeviceInGroup(d.id, grp.id)).length;
            return (
              <button
                key={grp.id}
                className={`kr-filter-btn ${effectiveFilter === grp.id ? "active" : ""}`}
                onClick={() => setDeviceFilter(grp.id)}
              >
                <span style={{ fontSize: 13.5, fontWeight: 600 }}>{grp.name}</span>
                <span style={{ fontSize: 11, color: "var(--text-muted)" }}>({grpCount})</span>
              </button>
            );
          })}

          <button
            className={`kr-filter-btn ${effectiveFilter === "vm" ? "active" : ""}`}
            onClick={() => setDeviceFilter("vm")}
          >
            <span style={{ fontSize: 13.5, fontWeight: 600 }}>{t("mobile.filterVm")}</span>
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("mobile.filterVmSub", { hosts: vmHostEntries.length, vms: totalVms })}
            </span>
          </button>

          <button
            className={`kr-filter-btn ${effectiveFilter === "desktop" ? "active" : ""}`}
            onClick={() => setDeviceFilter("desktop")}
          >
            <span style={{ fontSize: 13.5, fontWeight: 600 }}>{t("mobile.filterDesktop")}</span>
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("mobile.filterDesktopSub", { pcs: totalDesktops })}
            </span>
          </button>

          <button
            className={`kr-filter-btn ${effectiveFilter === "phone" ? "active" : ""}`}
            onClick={() => setDeviceFilter("phone")}
          >
            <span style={{ fontSize: 13.5, fontWeight: 600 }}>{t("mobile.filterPhone")}</span>
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("mobile.filterPhoneSub", { phones: totalPhones })}
            </span>
          </button>

          <button
            className={`kr-filter-btn ${effectiveFilter === "history" ? "active" : ""}`}
            onClick={() => setDeviceFilter("history")}
          >
            <span style={{ fontSize: 13.5, fontWeight: 600 }}>{t("mobile.filterHistory")}</span>
            <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
              {t("mobile.filterHistorySub", {
                nodes: unconnectedDiscovered.length + unconnectedBookmarks.length,
              })}
            </span>
          </button>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <button className="kr-btn primary" style={{ width: "100%", height: 38 }} onClick={onOpenAddModal}>
            + {t("mobile.addDeviceBtn")}
          </button>
        </div>
      </aside>

      {/* Main Content Area (Desktop & Mobile unified cards) */}
      <section className="kr-dashboard kr-scroll">
        {/* Mobile Horizontal Filter Chips (matches Mobile prototype top pill strip) */}
        <div className="kr-mobile-chips">
          <button
            className={`kr-chip-pill ${effectiveFilter === "all" ? "active" : ""}`}
            onClick={() => setDeviceFilter("all")}
          >
            {t("mobile.filterAll")} ({totalDevices})
          </button>
          {customGroups.map((grp) => {
            const grpCount = assignableDevices.filter((d) => isDeviceInGroup(d.id, grp.id)).length;
            return (
              <button
                key={grp.id}
                className={`kr-chip-pill ${effectiveFilter === grp.id ? "active" : ""}`}
                onClick={() => setDeviceFilter(grp.id)}
              >
                {grp.name} ({grpCount})
              </button>
            );
          })}
          <button
            className={`kr-chip-pill ${effectiveFilter === "vm" ? "active" : ""}`}
            onClick={() => setDeviceFilter("vm")}
          >
            {t("mobile.filterVm")} ({vmHostEntries.length})
          </button>
          <button
            className={`kr-chip-pill ${effectiveFilter === "desktop" ? "active" : ""}`}
            onClick={() => setDeviceFilter("desktop")}
          >
            {t("mobile.filterDesktop")} ({totalDesktops})
          </button>
          <button
            className={`kr-chip-pill ${effectiveFilter === "phone" ? "active" : ""}`}
            onClick={() => setDeviceFilter("phone")}
          >
            {t("mobile.filterPhone")} ({totalPhones})
          </button>
          <button
            className={`kr-chip-pill ${effectiveFilter === "history" ? "active" : ""}`}
            onClick={() => setDeviceFilter("history")}
          >
            {t("mobile.filterHistory")} ({unconnectedDiscovered.length + unconnectedBookmarks.length})
          </button>
        </div>

        {/* Search, Add Device, Group Edit & Refresh Toolbar */}
        <div className="kr-toolbar">
          <div style={{ flex: 1, minWidth: 0, position: "relative", display: "flex", alignItems: "center" }}>
            <span style={{ position: "absolute", left: 11, color: "var(--text-muted)", pointerEvents: "none", display: "flex" }}>
              <SearchIcon size={15} />
            </span>
            <input
              className="kr-input"
              style={{ paddingLeft: 34 }}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={t("mobile.searchPlaceholder")}
            />
          </div>
          <button
            type="button"
            className="kr-btn primary"
            title={t("mobile.addDeviceBtn")}
            aria-label={t("mobile.addDeviceBtn")}
            onClick={onOpenAddModal}
            style={{ height: 36, padding: "0 10px", gap: 4, flexShrink: 0 }}
          >
            <RemoteAssistPlusIcon size={14} />
            <span>{t("mobile.addDeviceShortBtn")}</span>
          </button>
          {hasWirelessSecondDisplayTarget && onOpenWirelessSecondDisplay && (
            <button
              type="button"
              className="kr-btn"
              title={t("secondDisplay.title")}
              aria-label={t("secondDisplay.title")}
              onClick={() => onOpenWirelessSecondDisplay(undefined)}
              style={{ height: 36, padding: "0 10px", gap: 5, flexShrink: 0 }}
            >
              <WirelessSecondDisplayIcon size={15} />
              <span className="kr-hide-mobile">{t("secondDisplay.shortBtn")}</span>
            </button>
          )}
          <button
            type="button"
            className="kr-btn"
            onClick={() => setGroupModalOpen(true)}
            style={{ height: 36, padding: "0 10px", gap: 5, flexShrink: 0 }}
          >
            <GroupFolderIcon size={14} />
            <span>{t("mobile.groupEditBtn")}</span>
          </button>
          <button type="button" className="kr-btn" onClick={onRefreshSync} style={{ height: 36, padding: "0 10px", flexShrink: 0 }}>
            {t("mobile.batchControlsBtn")}
          </button>
        </div>

        {/* Compact Phone Agent Quick Strip on Mobile only when agentHostStatus is active */}
        {agentHostStatus?.supported && (
          <div
            className="kr-card kr-show-mobile"
            style={{
              width: "100%",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              padding: "9px 12px",
              borderColor: agentHostStatus.listening ? "var(--online-border)" : "var(--border-subtle)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
              <span
                style={{
                  width: 8,
                  height: 8,
                  borderRadius: 999,
                  flexShrink: 0,
                  background: agentHostStatus.listening ? "var(--online)" : "var(--text-muted)",
                }}
              />
              <span style={{ fontSize: 12.5, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {agentHostStatus.listening
                  ? t("mobile.agentQuickReady", { port: agentHostStatus.krp_port })
                  : t("mobile.agentQuickPaused")}
              </span>
            </div>
            <button
              className="kr-btn"
              style={{ height: 30, minHeight: 30, fontSize: 11.5, flexShrink: 0 }}
              onClick={onOpenAgentSettings}
            >
              {t("mobile.agentQuickManage")}
            </button>
          </div>
        )}

        {/* Cloud Auto-Discovery Hero Banner if neither signed in nor Private Cloud configured */}
        {!account?.signed_in && !privateCloud?.enabled && (
          <div
            className="kr-card"
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              borderColor: "var(--accent-border)",
              background: "var(--accent-soft)",
            }}
          >
            <div style={{ minWidth: 200, flex: 1 }}>
              <div style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                {t("hosts.signInPromptTitle")}
              </div>
              <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 3, lineHeight: 1.45 }}>
                {t("hosts.signInPromptDesc")}
              </div>
            </div>
            <div style={{ display: "flex", gap: 8, flexShrink: 0, flexWrap: "wrap" }}>
              {isMobile ? (
                <button className="kr-btn primary" onClick={() => onOpenAuthModal("login")}>
                  {t("app.modeLogin")}
                </button>
              ) : (
                <>
                  <button className="kr-btn primary" onClick={() => onOpenAuthModal("qr")}>
                    {t("kuku.modeQrTab")}
                  </button>
                  <button className="kr-btn" onClick={() => onOpenAuthModal("login")}>
                    {t("app.modeLogin")}
                  </button>
                </>
              )}
              <button className="kr-btn" onClick={() => onOpenAuthModal("register")}>
                {t("app.modeRegister")}
              </button>
              <button className="kr-btn" onClick={() => onOpenAuthModal("private")}>
                {t("app.modePrivate")}
              </button>
            </div>
          </div>
        )}

        {/* Section 1: Grouped KuKuVM Emulator Hosts */}
        {showVmSection &&
          vmHostEntries
            .filter((entry) => {
              const id = entry.kind === "connected" ? entry.host.host_id : entry.node.device_id;
              if (!matchesGroupFilter(id)) return false;
              const name = entry.kind === "connected" ? entry.host.host_name : entry.node.display_name;
              const targets = entry.kind === "connected" ? entry.host.targets : entry.node.targets;
              return matchesQuery(name) || targets.some((tg) => matchesQuery(tg.name));
            })
            .map((entry) => {
              const groupId = entry.kind === "connected" ? entry.host.host_id : entry.node.device_id;
              const hostName = entry.kind === "connected" ? entry.host.host_name : entry.node.display_name;
              const subLine =
                entry.kind === "connected"
                  ? transportBadgeText(
                      t,
                      entry.host.transport_kind,
                      entry.host.rtt_ms,
                      isMobile,
                      isHostOnLan(entry.host)
                    )
                  : entry.node.online
                  ? t("hosts.targetsCount", { count: entry.node.targets.length })
                  : t("hosts.nodeOffline");
              const targets = entry.kind === "connected" ? entry.host.targets : entry.node.targets;
              const onlineCount = targets.filter((tg) => tg.status === "running" || tg.status === "online").length;
              const isHostOffline = entry.kind === "cloud" && !entry.node.online;
              const isCollapsed = collapsedGroups[groupId] ?? isHostOffline;

              return (
                <div key={groupId} className="kr-host-group">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      cursor: "pointer",
                    }}
                    onClick={() => toggleGroupCollapse(groupId, isHostOffline)}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                      <KukuLogo size={32} />
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 14, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {hostName}
                        </div>
                        <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>{subLine}</div>
                      </div>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                      {discoveredById.has(groupId) && (
                        <span className="kr-status-pill online">{t("hosts.lanReadyBadge")}</span>
                      )}
                      <span className={`kr-status-pill ${onlineCount > 0 ? "online" : "offline"}`}>
                        {t("mobile.hostGroupOnline", { online: onlineCount, total: targets.length })}
                      </span>
                      <span style={{ fontSize: 13, color: "var(--text-secondary)" }}>{isCollapsed ? "▸" : "▾"}</span>
                    </div>
                  </div>

                  {!isCollapsed && (
                    <>
                      <div className="kr-vm-grid">
                        {targets
                          .filter((tg) => matchesQuery(hostName) || matchesQuery(tg.name))
                          .map((tg) => {
                            const isLive = tg.status === "running" || tg.status === "online";
                            const thumb =
                              entry.kind === "connected"
                                ? thumbnails[`${entry.host.host_id}:${tg.id}`]
                                : undefined;
                            const openTargetFromCard = () => {
                              if (entry.kind === "connected") {
                                onEnterVmControl(entry.host.host_id, tg);
                              } else if (entry.node.online) {
                                onEnterCloudTarget(entry.node, tg.id, "window");
                              } else {
                                triggerHapticSafe("light");
                                onShowToast?.(t("hosts.offlineTapManageHint"));
                                openManageSheet({ kind: "cloud", node: entry.node, isDesktop: false });
                              }
                            };

                            const vmRowKey =
                              entry.kind === "connected"
                                ? `vm:${entry.host.host_id}:${tg.id}`
                                : `vmcloud:${entry.node.device_id}:${tg.id}`;
                            return (
                              <SwipeableDeviceRow
                                key={tg.id}
                                rowKey={vmRowKey}
                                openKey={swipedRowKey}
                                onOpenKeyChange={setSwipedRowKey}
                                deleting={deletingRowKey === vmRowKey}
                                manageLabel={t("hosts.manageAction")}
                                deleteLabel={
                                  entry.kind === "connected"
                                    ? t("hosts.disconnectBtn")
                                    : t("hosts.deleteAction")
                                }
                                onManage={() => {
                                  if (entry.kind === "connected") {
                                    openManageSheet({
                                      kind: "connected",
                                      host: entry.host,
                                      target: tg,
                                      isDesktop: false,
                                    });
                                  } else {
                                    openManageSheet({
                                      kind: "cloud",
                                      node: entry.node,
                                      isDesktop: false,
                                    });
                                  }
                                }}
                                onDelete={() => {
                                  if (entry.kind === "connected") {
                                    openManageSheet(
                                      {
                                        kind: "connected",
                                        host: entry.host,
                                        target: tg,
                                        isDesktop: false,
                                      },
                                      true
                                    );
                                  } else {
                                    openManageSheet(
                                      {
                                        kind: "cloud",
                                        node: entry.node,
                                        isDesktop: false,
                                      },
                                      true
                                    );
                                  }
                                }}
                                onTap={openTargetFromCard}
                              >
                              <div className="kr-vm-card kr-mobile-direct-card">
                                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                                  <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0 }}>
                                    <span className="kr-show-mobile" style={{ flexShrink: 0 }}>
                                      <KukuLogo size={26} />
                                    </span>
                                    <div style={{ minWidth: 0 }}>
                                      <div style={{ fontSize: 13.5, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                        {tg.name}
                                      </div>
                                      <div className="kr-show-mobile" style={{ fontSize: 11, color: "var(--text-muted)" }}>
                                        {tg.resolution[0]}×{tg.resolution[1]} · {tg.refresh_rate}Hz
                                      </div>
                                    </div>
                                  </div>
                                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                                    <span className={`kr-status-pill ${isLive ? "online" : "offline"}`}>
                                      {isLive ? t("hosts.onlineLabel") : t("hosts.nodeOffline")}
                                    </span>
                                    <span className="kr-show-mobile" style={{ fontSize: 14, color: "var(--text-muted)" }}>
                                      ›
                                    </span>
                                  </div>
                                </div>

                                <div
                                  role="button"
                                  tabIndex={0}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    openTargetFromCard();
                                  }}
                                  onKeyDown={(e) => {
                                    if (e.key === "Enter" || e.key === " ") {
                                      e.preventDefault();
                                      openTargetFromCard();
                                    }
                                  }}
                                  className={`kr-vm-preview kr-hide-mobile ${isLive && thumb ? "has-thumb" : isLive ? "" : "offline"}`}
                                  style={{ cursor: "pointer" }}
                                >
                                  {isLive && thumb ? (
                                    <img src={thumb} alt={tg.name} className="kr-vm-thumb-img" />
                                  ) : isLive ? (
                                    <div
                                      style={{
                                        width: "100%",
                                        height: "100%",
                                        display: "flex",
                                        alignItems: "center",
                                        justifyContent: "center",
                                      }}
                                    >
                                      <KukuLogo size={38} />
                                    </div>
                                  ) : (
                                    <div
                                      style={{
                                        width: "100%",
                                        height: "100%",
                                        display: "flex",
                                        alignItems: "center",
                                        justifyContent: "center",
                                      }}
                                    >
                                      <OfflineScreenArt size={42} />
                                    </div>
                                  )}
                                </div>

                                {/* Desktop Only: Remote Control + Outer Boot/Stop Buttons (hidden on mobile per UX spec) */}
                                <div className="kr-hide-mobile" style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                                  {entry.kind === "connected" ? (
                                    <>
                                      <button
                                        className="kr-btn primary"
                                        style={{ flex: 1 }}
                                        onClick={() => onEnterVmControl(entry.host.host_id, tg)}
                                      >
                                        {t("hosts.watchStream")}
                                      </button>
                                      {tg.capabilities.android?.supports_vm_lifecycle && (
                                        <button
                                          className="kr-btn"
                                          onClick={() =>
                                            onControlTarget(entry.host.host_id, tg.id, isLive ? "stop" : "start")
                                          }
                                        >
                                          {isLive ? t("hosts.stopTarget") : t("hosts.startTarget")}
                                        </button>
                                      )}
                                    </>
                                  ) : (
                                    <button
                                      className="kr-btn primary"
                                      style={{ width: "100%" }}
                                      disabled={!entry.node.online || connecting}
                                      onClick={() => onEnterCloudTarget(entry.node, tg.id, "window")}
                                    >
                                      {t("hosts.watchStream")}
                                    </button>
                                  )}
                                </div>
                              </div>
                              </SwipeableDeviceRow>
                            );
                          })}
                      </div>

                      {entry.kind === "connected" && (
                        <div style={{ display: "flex", justifyContent: "flex-end", gap: 10, fontSize: 11.5 }}>
                          <button className="kr-btn" onClick={() => onRefreshHostTargets(entry.host.host_id)}>
                            {t("hosts.refreshBtn")}
                          </button>
                          <button className="kr-btn danger" onClick={() => onDisconnectHost(entry.host.host_id)}>
                            {t("hosts.disconnectBtn")}
                          </button>
                        </div>
                      )}
                    </>
                  )}
                </div>
              );
            })}

        {/* Section 1.5: Windows & macOS Controlled Desktop PCs */}
        {showDesktopSection && desktopHostEntries.length > 0 && (
          <div className="kr-phone-grid">
            {desktopHostEntries
              .filter((entry) => {
                const id = entry.kind === "connected" ? entry.host.host_id : entry.node.device_id;
                if (!matchesGroupFilter(id)) return false;
                const lbl = entry.kind === "connected" ? entry.host.host_name : entry.node.display_name;
                return matchesQuery(lbl);
              })
              .map((entry) => {
                if (entry.kind === "connected") {
                  const targets = entry.host.targets;
                  const primaryTarget = targets[0];
                  const thumb = primaryTarget
                    ? thumbnails[`${entry.host.host_id}:${primaryTarget.id}`]
                    : undefined;
                  const connRowKey = `conn:${entry.host.host_id}`;
                  const displayHostName = resolveDisplayName(entry.host.host_id, entry.host.host_name);
                  return (
                    <SwipeableDeviceRow
                      key={entry.host.host_id}
                      rowKey={connRowKey}
                      openKey={swipedRowKey}
                      onOpenKeyChange={setSwipedRowKey}
                      deleting={deletingRowKey === connRowKey}
                      manageLabel={t("hosts.manageAction")}
                      deleteLabel={t("hosts.disconnectBtn")}
                      onManage={() => {
                        if (primaryTarget) {
                          openManageSheet({
                            kind: "connected",
                            host: entry.host,
                            target: primaryTarget,
                            isDesktop: true,
                          });
                        }
                      }}
                      onDelete={() => {
                        if (primaryTarget) {
                          openManageSheet(
                            {
                              kind: "connected",
                              host: entry.host,
                              target: primaryTarget,
                              isDesktop: true,
                            },
                            true
                          );
                        } else {
                          onDisconnectHost(entry.host.host_id);
                        }
                      }}
                      onTap={() => {
                        if (primaryTarget) onEnterVmControl(entry.host.host_id, primaryTarget);
                      }}
                    >
                    <div className="kr-phone-card kr-mobile-direct-card">
                      <div
                        className="kr-phone-thumb kr-hide-mobile"
                        style={{ overflow: "hidden", cursor: primaryTarget ? "pointer" : "default" }}
                        onClick={() => {
                          if (primaryTarget) onEnterVmControl(entry.host.host_id, primaryTarget);
                        }}
                      >
                        {thumb ? (
                          <img
                            src={thumb}
                            alt={displayHostName}
                            style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
                          />
                        ) : (
                          <MacHostIcon size={26} />
                        )}
                      </div>
                      <span className="kr-mobile-device-badge kr-show-mobile">
                        <MacHostIcon size={20} />
                      </span>
                      <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6, minWidth: 0 }}>
                          <span style={{ flex: "1 1 auto", minWidth: 0, fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {displayHostName}
                          </span>
                          <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
                            {(() => {
                              const chip = resolveHostTransportSummary(t, entry.host, {
                                compact: true,
                                includeRtt: true,
                              });
                              return (
                                <span className={`kr-pro-transport-chip ${chip.tone}`}>
                                  {chip.label}
                                </span>
                              );
                            })()}
                            <button
                              type="button"
                              className="kr-btn kr-show-mobile"
                              style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                              onClick={(e) => {
                                e.stopPropagation();
                                if (primaryTarget) {
                                  openManageSheet({
                                    kind: "connected",
                                    host: entry.host,
                                    target: primaryTarget,
                                    isDesktop: true,
                                  });
                                }
                              }}
                            >
                              ⋯
                            </button>
                          </div>
                        </div>
                        <div className="kr-show-mobile" style={{ fontSize: 11.5, color: "var(--text-secondary)", alignItems: "center", justifyContent: "space-between" }}>
                          <span>{t("hosts.bgKeepaliveHint")}</span>
                          <span style={{ color: "var(--accent-text)", fontWeight: 600 }}>{t("hosts.tapToControl")} ›</span>
                        </div>
                        <div className="kr-hide-mobile" style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                          {targets.map((tg) => (
                            <button
                              key={tg.id}
                              className="kr-btn primary"
                              onClick={() => onEnterVmControl(entry.host.host_id, tg)}
                            >
                              {targets.length > 1 ? tg.name : t("hosts.watchStream")}
                            </button>
                          ))}
                          {primaryTarget && (
                            <>
                              {isDesktopTargetSecondDisplayEligible(primaryTarget) &&
                                onOpenWirelessSecondDisplay && (
                                  <button
                                    className="kr-btn"
                                    onClick={() => onOpenWirelessSecondDisplay(entry.host.host_id)}
                                  >
                                    {t("secondDisplay.shortBtn")}
                                  </button>
                                )}
                              <button
                                className="kr-btn"
                                onClick={() => onSelectConnectedTarget(entry.host, primaryTarget, "terminal")}
                              >
                                {t("terminal.toolRemoteTerminal")}
                              </button>
                              <button
                                className="kr-btn"
                                onClick={() => onSelectConnectedTarget(entry.host, primaryTarget, "transfer")}
                              >
                                {t("mobile.tabTools")}
                              </button>
                            </>
                          )}
                          <button className="kr-btn danger" onClick={() => onDisconnectHost(entry.host.host_id)}>
                            {t("hosts.disconnectBtn")}
                          </button>
                        </div>
                      </div>
                    </div>
                    </SwipeableDeviceRow>
                  );
                }

                const n = entry.node;
                const canStreamDesktop = n.online && n.krp_port > 0;
                const cloudRowKey = `cloud:${n.device_id}`;
                const displayNodeName = resolveDisplayName(n.device_id, n.display_name);
                return (
                  <SwipeableDeviceRow
                    key={n.device_id}
                    rowKey={cloudRowKey}
                    openKey={swipedRowKey}
                    onOpenKeyChange={setSwipedRowKey}
                    deleting={deletingRowKey === cloudRowKey}
                    manageLabel={t("hosts.manageAction")}
                    deleteLabel={t("hosts.deleteAction")}
                    onManage={() => openManageSheet({ kind: "cloud", node: n, isDesktop: true })}
                    onDelete={() => openManageSheet({ kind: "cloud", node: n, isDesktop: true }, true)}
                    onTap={() => {
                      if (canStreamDesktop) {
                        onConnectCloudNode(n, n.targets[0]?.id);
                      } else {
                        triggerHapticSafe("light");
                        onShowToast?.(
                          n.online ? t("hosts.hostPausedTapHint") : t("hosts.offlineTapManageHint")
                        );
                        openManageSheet({ kind: "cloud", node: n, isDesktop: true });
                      }
                    }}
                  >
                  <div className="kr-phone-card kr-mobile-direct-card">
                    <div className="kr-phone-thumb kr-hide-mobile">
                      {n.online ? <MacHostIcon size={26} /> : <OfflineScreenArt size={26} />}
                    </div>
                    <span className="kr-mobile-device-badge kr-show-mobile">
                      <MacHostIcon size={20} />
                    </span>
                    <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                        <span style={{ fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {displayNodeName}
                        </span>
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          <span className={`kr-status-pill ${n.online ? "online" : "offline"}`}>
                            {n.online ? t("hosts.onlineLabel") : t("hosts.nodeOffline")}
                          </span>
                          <button
                            type="button"
                            className="kr-btn kr-show-mobile"
                            style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                            onClick={(e) => {
                              e.stopPropagation();
                              openManageSheet({
                                kind: "cloud",
                                node: n,
                                isDesktop: true,
                              });
                            }}
                          >
                            ⋯
                          </button>
                        </div>
                      </div>
                      {n.online && n.krp_port <= 0 && (
                        <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                          {t("kuku.desktopSignedInNoHost")}
                        </div>
                      )}
                      <div className="kr-hide-mobile" style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                        <button
                          className="kr-btn primary"
                          disabled={!canStreamDesktop || connecting}
                          onClick={() => onConnectCloudNode(n, n.targets[0]?.id)}
                        >
                          {t("hosts.watchStream")}
                        </button>
                        {canStreamDesktop &&
                          isMeshNodeSecondDisplayEligible(n) &&
                          onOpenWirelessSecondDisplay && (
                            <button
                              className="kr-btn"
                              disabled={connecting}
                              onClick={() => onOpenWirelessSecondDisplay(n.device_id)}
                            >
                              {t("secondDisplay.shortBtn")}
                            </button>
                          )}
                      </div>
                    </div>
                  </div>
                  </SwipeableDeviceRow>
                );
              })}
          </div>
        )}

        {/* Section 2: Physical Android Phones & Tablets + LAN / Saved Peers */}
        {(showPhoneSection || showHistorySection) && (
          <div className="kr-phone-grid">
            {showPhoneSection &&
              phoneHostEntries
                .filter((entry) => {
                  const id = entry.kind === "connected" ? entry.host.host_id : entry.node.device_id;
                  if (!matchesGroupFilter(id)) return false;
                  const lbl = entry.kind === "connected" ? entry.host.host_name : entry.node.display_name;
                  return matchesQuery(lbl);
                })
                .map((entry) => {
                  if (entry.kind === "connected") {
                    const tg = entry.host.targets[0];
                    const isActive = activeHostId === entry.host.host_id && activeTargetId === tg?.id;
                    const canBlackout = tg?.capabilities.android?.supports_amoled_blackout_keepawake ?? false;
                    const phoneThumb = tg ? thumbnails[`${entry.host.host_id}:${tg.id}`] : undefined;

                    const connPhoneRowKey = `conn:${entry.host.host_id}`;
                    const displayPhoneHost = resolveDisplayName(entry.host.host_id, entry.host.host_name);
                    return (
                      <SwipeableDeviceRow
                        key={entry.host.host_id}
                        rowKey={connPhoneRowKey}
                        openKey={swipedRowKey}
                        onOpenKeyChange={setSwipedRowKey}
                        deleting={deletingRowKey === connPhoneRowKey}
                        manageLabel={t("hosts.manageAction")}
                        deleteLabel={t("hosts.disconnectBtn")}
                        onManage={() => {
                          if (tg) {
                            openManageSheet({
                              kind: "connected",
                              host: entry.host,
                              target: tg,
                              isDesktop: false,
                            });
                          }
                        }}
                        onDelete={() => {
                          if (tg) {
                            openManageSheet(
                              {
                                kind: "connected",
                                host: entry.host,
                                target: tg,
                                isDesktop: false,
                              },
                              true
                            );
                          } else {
                            onDisconnectHost(entry.host.host_id);
                          }
                        }}
                        onTap={() => {
                          if (tg) onSelectConnectedTarget(entry.host, tg, "stage");
                        }}
                      >
                      <div className="kr-phone-card kr-mobile-direct-card">
                        <div className="kr-phone-thumb kr-hide-mobile" style={{ overflow: "hidden" }}>
                          {phoneThumb ? (
                            <img
                              src={phoneThumb}
                              alt={displayPhoneHost}
                              style={{ width: "100%", height: "100%", objectFit: "cover", display: "block" }}
                            />
                          ) : (
                            <PhoneDeviceIcon size={24} />
                          )}
                        </div>
                        <span className="kr-mobile-device-badge kr-show-mobile">
                          <PhoneDeviceIcon size={20} />
                        </span>
                        <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                            <span style={{ fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                              {displayPhoneHost}
                            </span>
                            <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
                              {(() => {
                                const chip = resolveHostTransportSummary(t, entry.host, {
                                  compact: true,
                                  includeRtt: true,
                                });
                                return (
                                  <span className={`kr-pro-transport-chip ${chip.tone}`}>
                                    {chip.label}
                                  </span>
                                );
                              })()}
                              <button
                                type="button"
                                className="kr-btn kr-show-mobile"
                                style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  if (tg) {
                                    openManageSheet({
                                      kind: "connected",
                                      host: entry.host,
                                      target: tg,
                                      isDesktop: false,
                                    });
                                  }
                                }}
                              >
                                ⋯
                              </button>
                            </div>
                          </div>
                          <div className="kr-show-mobile" style={{ fontSize: 11.5, color: "var(--text-secondary)", alignItems: "center", justifyContent: "space-between" }}>
                            <span>{t("hosts.bgKeepaliveHint")}</span>
                            <span style={{ color: "var(--accent-text)", fontWeight: 600 }}>{t("hosts.tapToControl")} ›</span>
                          </div>
                          <div className="kr-hide-mobile" style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                            {tg && (
                              <>
                                <button
                                  className={`kr-btn ${isActive ? "active" : "primary"}`}
                                  onClick={() => onSelectConnectedTarget(entry.host, tg, "stage")}
                                >
                                  {isActive ? t("hosts.watching") : t("hosts.watchStream")}
                                </button>
                                <button
                                  className="kr-btn"
                                  onClick={() => onSelectConnectedTarget(entry.host, tg, "transfer")}
                                >
                                  {t("mobile.tabTools")}
                                </button>
                              </>
                            )}
                            {canBlackout && tg && (
                              <button
                                className="kr-btn"
                                onClick={() => onControlTarget(entry.host.host_id, tg.id, "blackout_on")}
                              >
                                {t("hosts.blackoutOn")}
                              </button>
                            )}
                            <button className="kr-btn danger" onClick={() => onDisconnectHost(entry.host.host_id)}>
                              {t("hosts.disconnectBtn")}
                            </button>
                          </div>
                        </div>
                      </div>
                      </SwipeableDeviceRow>
                    );
                  }

                  const n = entry.node;
                  const cloudPhoneRowKey = `cloud:${n.device_id}`;
                  const displayPhoneNode = resolveDisplayName(n.device_id, n.display_name);
                  return (
                    <SwipeableDeviceRow
                      key={n.device_id}
                      rowKey={cloudPhoneRowKey}
                      openKey={swipedRowKey}
                      onOpenKeyChange={setSwipedRowKey}
                      deleting={deletingRowKey === cloudPhoneRowKey}
                      manageLabel={t("hosts.manageAction")}
                      deleteLabel={t("hosts.deleteAction")}
                      onManage={() => openManageSheet({ kind: "cloud", node: n, isDesktop: false })}
                      onDelete={() => openManageSheet({ kind: "cloud", node: n, isDesktop: false }, true)}
                      onTap={() => {
                        if (n.online) {
                          onConnectCloudNode(n);
                        } else {
                          triggerHapticSafe("light");
                          onShowToast?.(t("hosts.offlineTapManageHint"));
                          openManageSheet({ kind: "cloud", node: n, isDesktop: false });
                        }
                      }}
                    >
                    <div className="kr-phone-card kr-mobile-direct-card">
                      <div className="kr-phone-thumb kr-hide-mobile">
                        {n.online ? <PhoneDeviceIcon size={24} /> : <OfflineScreenArt size={26} />}
                      </div>
                      <span className="kr-mobile-device-badge kr-show-mobile">
                        <PhoneDeviceIcon size={20} />
                      </span>
                      <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                          <span style={{ fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {displayPhoneNode}
                          </span>
                          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                            <span className={`kr-status-pill ${n.online ? "online" : "offline"}`}>
                              {n.online ? t("hosts.onlineLabel") : t("hosts.nodeOffline")}
                            </span>
                            <button
                              type="button"
                              className="kr-btn kr-show-mobile"
                              style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                              onClick={(e) => {
                                e.stopPropagation();
                                openManageSheet({
                                  kind: "cloud",
                                  node: n,
                                  isDesktop: false,
                                });
                              }}
                            >
                              ⋯
                            </button>
                          </div>
                        </div>
                        <div className="kr-hide-mobile" style={{ display: "flex", gap: 6 }}>
                          <button
                            className="kr-btn primary"
                            disabled={!n.online || connecting}
                            onClick={() => onConnectCloudNode(n)}
                          >
                            {t("hosts.watchStream")}
                          </button>
                        </div>
                      </div>
                    </div>
                    </SwipeableDeviceRow>
                  );
                })}

            {showHistorySection &&
              unconnectedDiscovered
                .filter(
                  (p) =>
                    matchesGroupFilter(p.beacon.host_id) &&
                    (matchesQuery(resolveDisplayName(p.beacon.host_id, p.beacon.host_name)) ||
                      matchesQuery(p.beacon.host_name) ||
                      matchesQuery(p.addr))
                )
                .map((p) => {
                  const lanRowKey = `lan:${p.beacon.host_id}`;
                  const isDesk = isDesktopPeerPlatform(p.beacon.platform);
                  const displayLanName = resolveDisplayName(p.beacon.host_id, p.beacon.host_name);
                  return (
                  <SwipeableDeviceRow
                    key={p.beacon.host_id}
                    rowKey={lanRowKey}
                    openKey={swipedRowKey}
                    onOpenKeyChange={setSwipedRowKey}
                    deleting={deletingRowKey === lanRowKey}
                    manageLabel={t("hosts.manageAction")}
                    deleteLabel={t("hosts.deleteAction")}
                    onManage={() => openManageSheet({ kind: "discovered", peer: p, isDesktop: isDesk })}
                    onDelete={() => openManageSheet({ kind: "discovered", peer: p, isDesktop: isDesk }, true)}
                    onTap={() => onConnectAddr(displayLanName, p.addr, p.beacon.requires_pin)}
                  >
                  <div className="kr-phone-card kr-mobile-direct-card">
                    <div className="kr-phone-thumb kr-hide-mobile">
                      {isDesk ? (
                        <MacHostIcon size={26} />
                      ) : (
                        <PhoneDeviceIcon size={24} />
                      )}
                    </div>
                    <span className="kr-mobile-device-badge kr-show-mobile">
                      {isDesk ? (
                        <MacHostIcon size={20} />
                      ) : (
                        <PhoneDeviceIcon size={20} />
                      )}
                    </span>
                    <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                        <span style={{ fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {displayLanName}
                        </span>
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          <span className="kr-status-pill online">{t("hosts.discoveredLabel")}</span>
                          <button
                            type="button"
                            className="kr-btn kr-show-mobile"
                            style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                            onClick={(e) => {
                              e.stopPropagation();
                              openManageSheet({ kind: "discovered", peer: p, isDesktop: isDesk });
                            }}
                          >
                            ⋯
                          </button>
                        </div>
                      </div>
                      <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                        {p.addr} · {p.beacon.running_count}/{p.beacon.target_count}
                        {p.beacon.requires_pin ? ` · ${t("hosts.pinNeededBadge")}` : ""}
                      </div>
                      <div className="kr-hide-mobile" style={{ display: "flex", gap: 6 }}>
                        <button
                          className="kr-btn primary"
                          disabled={connecting}
                          onClick={() => onConnectAddr(displayLanName, p.addr, p.beacon.requires_pin)}
                        >
                          {t("hosts.connectBtn")}
                        </button>
                      </div>
                    </div>
                  </div>
                  </SwipeableDeviceRow>
                  );
                })}

            {showHistorySection &&
              unconnectedBookmarks
                .filter(
                  (bm) =>
                    matchesGroupFilter(bm.host_id) &&
                    (matchesQuery(resolveDisplayName(bm.host_id, bm.host_name)) ||
                      matchesQuery(bm.host_name) ||
                      matchesQuery(bm.addr))
                )
                .map((bm) => {
                  const bmRowKey = `bm:${bm.host_id}`;
                  const displayBmName = resolveDisplayName(bm.host_id, bm.host_name);
                  return (
                  <SwipeableDeviceRow
                    key={bm.host_id}
                    rowKey={bmRowKey}
                    openKey={swipedRowKey}
                    onOpenKeyChange={setSwipedRowKey}
                    deleting={deletingRowKey === bmRowKey}
                    manageLabel={t("hosts.manageAction")}
                    deleteLabel={t("hosts.deleteAction")}
                    onManage={() => openManageSheet({ kind: "bookmark", bookmark: bm })}
                    onDelete={() => openManageSheet({ kind: "bookmark", bookmark: bm }, true)}
                    onTap={() => onConnectAddr(displayBmName, bm.addr, false, bm.security_pin)}
                  >
                  <div className="kr-phone-card kr-mobile-direct-card">
                    <div className="kr-phone-thumb kr-hide-mobile">
                      <MacHostIcon size={26} />
                    </div>
                    <span className="kr-mobile-device-badge kr-show-mobile">
                      <MacHostIcon size={20} />
                    </span>
                    <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 6 }}>
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                        <span style={{ fontSize: 13.5, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {displayBmName}
                        </span>
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          <span className="kr-status-pill offline">{t("hosts.bookmarksLabel")}</span>
                          <button
                            type="button"
                            className="kr-btn kr-show-mobile"
                            style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 12 }}
                            onClick={(e) => {
                              e.stopPropagation();
                              openManageSheet({ kind: "bookmark", bookmark: bm });
                            }}
                          >
                            ⋯
                          </button>
                        </div>
                      </div>
                      <div style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>{bm.addr}</div>
                      <div className="kr-hide-mobile" style={{ display: "flex", gap: 6 }}>
                        <button
                          className="kr-btn"
                          disabled={connecting}
                          onClick={() => onConnectAddr(displayBmName, bm.addr, false, bm.security_pin)}
                        >
                          {t("hosts.connectBtn")}
                        </button>
                      </div>
                    </div>
                  </div>
                  </SwipeableDeviceRow>
                  );
                })}
          </div>
        )}

        {totalDevices === 0 && account?.signed_in && (
          <div className="kr-card" style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.6 }}>
            {t("hosts.cloudEmptyOnline")}
          </div>
        )}

        {hiddenDeviceKeys.length > 0 && (
          <div style={{ display: "flex", justifyContent: "center", paddingTop: 4 }}>
            <button
              type="button"
              className="kr-btn"
              style={{ height: 30, fontSize: 12, borderRadius: 999 }}
              onClick={() => {
                clearHiddenDevices();
                onShowToast?.(t("hosts.hiddenRestoredToast"));
              }}
            >
              {t("hosts.restoreHiddenBtn", { count: hiddenDeviceKeys.length })}
            </button>
          </div>
        )}

        {/* Unified Device Management & Delete Bottom Sheet */}
        {mobileDetail && (() => {
          const d = mobileDetail;
          const devId =
            d.kind === "connected"
              ? d.host.host_id
              : d.kind === "cloud"
              ? d.node.device_id
              : d.kind === "discovered"
              ? d.peer.beacon.host_id
              : d.bookmark.host_id;
          const originalName =
            d.kind === "connected"
              ? d.host.host_name
              : d.kind === "cloud"
              ? d.node.display_name
              : d.kind === "discovered"
              ? d.peer.beacon.host_name
              : d.bookmark.host_name;
          const displayTitle = resolveDisplayName(devId, originalName);
          const isDesktop = d.kind === "bookmark" ? true : d.isDesktop;
          const isOnline =
            d.kind === "connected"
              ? true
              : d.kind === "cloud"
              ? d.node.online
              : d.kind === "discovered"
              ? true
              : false;
          const canControl =
            d.kind === "connected"
              ? true
              : d.kind === "cloud"
              ? d.node.online && (!d.isDesktop || d.node.krp_port > 0)
              : true;
          const subline =
            d.kind === "connected"
              ? `${d.target.resolution[0]}×${d.target.resolution[1]} · ${d.target.refresh_rate}Hz`
              : d.kind === "cloud"
              ? `${d.node.os_platform}${d.node.online ? "" : ` · ${t("hosts.nodeOffline")}`}`
              : d.kind === "discovered"
              ? `${d.peer.addr} · ${d.peer.beacon.platform}`
              : d.bookmark.addr;

          return (
            <div
              className="kr-kuku-sheet-backdrop"
              onClick={() => {
                setMobileDetail(null);
                setSheetDeleteConfirm(false);
              }}
            >
              <div
                className="kr-kuku-sheet"
                onClick={(e) => e.stopPropagation()}
              >
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                    {isDesktop ? <MacHostIcon size={26} /> : <PhoneDeviceIcon size={24} />}
                    <div style={{ minWidth: 0 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <span style={{ fontSize: 15, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {displayTitle}
                        </span>
                        <span className={`kr-status-pill ${isOnline ? "online" : "offline"}`}>
                          {isOnline ? t("hosts.onlineLabel") : t("hosts.nodeOffline")}
                        </span>
                        {d.kind === "connected" && (() => {
                          const chip = resolveHostTransportSummary(t, d.host, {
                            compact: false,
                            includeRtt: true,
                          });
                          return (
                            <span className={`kr-pro-transport-chip ${chip.tone}`}>
                              {chip.label}
                            </span>
                          );
                        })()}
                      </div>
                      <div style={{ fontSize: 11.5, opacity: 0.72, marginTop: 2 }}>
                        {subline}
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 12 }}
                    onClick={() => {
                      setMobileDetail(null);
                      setSheetDeleteConfirm(false);
                    }}
                  >
                    {t("stage.mobileCloseSheet")}
                  </button>
                </div>

                {/* Editable Device Alias / Remark */}
                <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                  <span style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
                    {t("hosts.deviceAliasLabel")}
                  </span>
                  <div style={{ display: "flex", gap: 8 }}>
                    <input
                      className="kr-input"
                      style={{ flex: 1, height: 34, fontSize: 13 }}
                      value={aliasDraft}
                      maxLength={40}
                      placeholder={originalName}
                      onChange={(e) => setAliasDraft(e.target.value)}
                    />
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 34, padding: "0 12px", fontSize: 12.5 }}
                      onClick={() => {
                        saveAlias(devId, aliasDraft);
                        onSetDeviceRemark?.(devId, aliasDraft);
                        triggerHapticSafe("light");
                        onShowToast?.(t("hosts.deviceAliasSavedToast"));
                      }}
                    >
                      {t("hosts.saveAliasBtn")}
                    </button>
                  </div>
                </div>

                {canControl && (
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ width: "100%", height: 40, fontSize: 14 }}
                    onClick={() => {
                      setMobileDetail(null);
                      setSheetDeleteConfirm(false);
                      if (d.kind === "connected") {
                        if (d.isDesktop) {
                          onEnterVmControl(d.host.host_id, d.target, false);
                        } else {
                          onSelectConnectedTarget(d.host, d.target, "stage", false);
                        }
                      } else if (d.kind === "cloud") {
                        onConnectCloudNode(d.node, d.node.targets[0]?.id, false);
                      } else if (d.kind === "discovered") {
                        onConnectAddr(displayTitle, d.peer.addr, d.peer.beacon.requires_pin);
                      } else {
                        onConnectAddr(displayTitle, d.bookmark.addr, false, d.bookmark.security_pin);
                      }
                    }}
                  >
                    {isDesktop ? t("proHome.enterDesktopBtn") : t("proHome.enterPhoneBtn")}
                  </button>
                )}

                {canControl && d.kind !== "connected" && onPromptPasswordConnect && (
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ width: "100%", height: 38 }}
                    onClick={() => {
                      setMobileDetail(null);
                      setSheetDeleteConfirm(false);
                      if (d.kind === "cloud") {
                        onPromptPasswordConnect({ label: displayTitle, meshNode: d.node });
                      } else if (d.kind === "discovered") {
                        onPromptPasswordConnect({ label: displayTitle, addr: d.peer.addr });
                      } else if (d.kind === "bookmark") {
                        onPromptPasswordConnect({ label: displayTitle, addr: d.bookmark.addr });
                      }
                    }}
                  >
                    {t("hosts.connectWithPasswordAction")}
                  </button>
                )}

                {(d.kind === "connected" || (d.kind === "cloud" && canControl)) && (
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 38 }}
                      onClick={() => {
                        setMobileDetail(null);
                        setSheetDeleteConfirm(false);
                        if (d.kind === "connected") {
                          if (d.isDesktop) {
                            onEnterVmControl(d.host.host_id, d.target, true);
                          } else {
                            onSelectConnectedTarget(d.host, d.target, "stage", true);
                          }
                        } else {
                          onConnectCloudNode(d.node, d.node.targets[0]?.id, true);
                        }
                      }}
                    >
                      {t("proHome.toolViewMode")}
                    </button>

                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 38 }}
                      onClick={() => {
                        setMobileDetail(null);
                        setSheetDeleteConfirm(false);
                        if (d.kind === "connected") {
                          onSelectConnectedTarget(d.host, d.target, "transfer");
                        } else {
                          onEnterCloudTarget(
                            d.node,
                            d.node.targets[0]?.id ?? "primary",
                            "transfer"
                          );
                        }
                      }}
                    >
                      {t("proHome.toolFileTransfer")}
                    </button>
                  </div>
                )}

                {isDesktop &&
                  (d.kind === "connected" || (d.kind === "cloud" && canControl)) &&
                  ((d.kind === "connected" && isDesktopTargetSecondDisplayEligible(d.target)) ||
                    (d.kind === "cloud" && isMeshNodeSecondDisplayEligible(d.node))) &&
                  onOpenWirelessSecondDisplay && (
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ width: "100%", height: 38 }}
                      onClick={() => {
                        setMobileDetail(null);
                        setSheetDeleteConfirm(false);
                        onOpenWirelessSecondDisplay(
                          d.kind === "connected" ? d.host.host_id : d.node.device_id
                        );
                      }}
                    >
                      <WirelessSecondDisplayIcon size={15} />
                      <span>{t("secondDisplay.shortBtn")}</span>
                    </button>
                  )}

                {isDesktop && (d.kind === "connected" || (d.kind === "cloud" && canControl)) && (
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ width: "100%", height: 38 }}
                    onClick={() => {
                      setMobileDetail(null);
                      setSheetDeleteConfirm(false);
                      if (d.kind === "connected") {
                        onSelectConnectedTarget(d.host, d.target, "terminal");
                      } else {
                        onEnterCloudTarget(
                          d.node,
                          d.node.targets[0]?.id ?? "primary",
                          "terminal"
                        );
                      }
                    }}
                  >
                    {t("terminal.toolRemoteTerminal")}
                  </button>
                )}

                {customGroups.length > 0 && (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                    <span style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
                      {t("mobile.groupAssignLabel")}
                    </span>
                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                      {customGroups.map((grp) => {
                        const inGrp = isDeviceInGroup(devId, grp.id);
                        return (
                          <button
                            key={grp.id}
                            type="button"
                            className={`kr-chip-pill ${inGrp ? "active" : ""}`}
                            style={{ height: 28, fontSize: 11.5 }}
                            onClick={() => toggleDeviceInGroup(devId, grp.id)}
                          >
                            {inGrp ? `✓ ${grp.name}` : `+ ${grp.name}`}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}

                {/* Secondary Utilities + Confirmed Delete / Disconnect */}
                <div style={{ display: "flex", gap: 8 }}>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ flex: 1, height: 36 }}
                    onClick={() => {
                      void copyTextSafe(devId).then((ok) => {
                        if (ok) onShowToast?.(t("hosts.deviceIdCopiedToast"));
                      });
                    }}
                  >
                    {t("hosts.copyDeviceIdBtn")}
                  </button>
                  {d.kind === "connected" && (
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ flex: 1, height: 36 }}
                      onClick={() => {
                        onRefreshHostTargets(d.host.host_id);
                        setMobileDetail(null);
                      }}
                    >
                      {t("proHome.toolRefresh")}
                    </button>
                  )}
                </div>

                {!sheetDeleteConfirm ? (
                  <button
                    type="button"
                    className="kr-btn danger"
                    style={{ width: "100%", height: 38 }}
                    onClick={() => {
                      triggerHapticSafe("medium");
                      setSheetDeleteConfirm(true);
                    }}
                  >
                    {d.kind === "connected"
                      ? t("hosts.disconnectBtn")
                      : t("hosts.deleteDeviceBtn")}
                  </button>
                ) : (
                  <div
                    style={{
                      padding: "10px 12px",
                      borderRadius: 10,
                      background: "rgba(239, 68, 68, 0.12)",
                      border: "1px solid rgba(239, 68, 68, 0.35)",
                      display: "flex",
                      flexDirection: "column",
                      gap: 8,
                    }}
                  >
                    <div style={{ fontSize: 12, color: "var(--text-strong)", lineHeight: 1.45 }}>
                      {d.kind === "connected"
                        ? t("hosts.confirmDisconnectHint", { name: displayTitle })
                        : t("hosts.confirmDeleteDeviceHint", { name: displayTitle })}
                    </div>
                    <div style={{ display: "flex", gap: 8 }}>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ flex: 1, height: 34 }}
                        onClick={() => setSheetDeleteConfirm(false)}
                      >
                        {t("common.cancel")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn danger"
                        style={{ flex: 1, height: 34, fontWeight: 700 }}
                        onClick={() => executeAnimatedDelete(d)}
                      >
                        {d.kind === "connected"
                          ? t("hosts.confirmDisconnectBtn")
                          : t("hosts.confirmDeleteBtn")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            </div>
          );
        })()}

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
      </section>
    </div>
  );
}
