import { useCallback, useEffect, useRef, useState } from "react";
import { isWebControllerRuntime, remoteApi } from "../api/remote";
import { SelfHostedRelayQuickDeployCard } from "./SelfHostedRelayDeployModal";
import type {
  AccountSessionView,
  ConnectedHostView,
  DeviceEnrollTokenView,
  DiscoveredPeer,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  RelayLinkMode,
  RemoteTargetSummary,
  SelfHostedRelayNode,
} from "../types/remote";

export type AddDeviceTab = "peer_id" | "linux" | "lan" | "account";

function shellQuoteDouble(raw: string): string {
  return `"${raw.replace(/(["\\$`])/g, "\\$1")}"`;
}

interface AddDeviceModalProps {
  open: boolean;
  initialTab?: AddDeviceTab;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  language?: string;
  isMobile: boolean;
  account: AccountSessionView | null;
  cloudNodes?: MeshNodeSummary[];
  onPollCloudNodes?: () => Promise<MeshNodeSummary[]>;
  onConnectEnrolledNode?: (node: MeshNodeSummary, openTerminal: boolean) => void;
  onShowToast?: (msg: string) => void;
  privateCloud: PrivateCloudStatusView | null;
  privateNodeInput: string;
  setPrivateNodeInput: (v: string) => void;
  privateKeyInput: string;
  setPrivateKeyInput: (v: string) => void;
  privateBusy: boolean;
  onSavePrivateCloud: () => void;
  onCopyPeerId: (code: string) => void;
  onSyncAccountDevices: () => void;
  peerIdInput: string;
  setPeerIdInput: (v: string) => void;
  manualAddr: string;
  setManualAddr: (v: string) => void;
  pinInput: string;
  setPinInput: (v: string) => void;
  connecting: boolean;
  scanning: boolean;
  officialNodes: OfficialRelayNodeCert[];
  selectedOfficialNodeId: string;
  setSelectedOfficialNodeId: (v: string) => void;
  selfHostedNodes: SelfHostedRelayNode[];
  selectedSelfHostedId: string;
  setSelectedSelfHostedId: (v: string) => void;
  shNameInput: string;
  setShNameInput: (v: string) => void;
  shUrlInput: string;
  setShUrlInput: (v: string) => void;
  shPubkeyInput: string;
  setShPubkeyInput: (v: string) => void;
  shKeyInput: string;
  setShKeyInput: (v: string) => void;
  shRoomInput: string;
  setShRoomInput: (v: string) => void;
  shLinkModeInput?: RelayLinkMode;
  setShLinkModeInput?: (v: RelayLinkMode) => void;
  onOpenQrScanner: () => void;
  onOpenAuthModal: (mode: "qr" | "login" | "register" | "private") => void;
  onScanLan: () => void;
  discoveredPeers?: DiscoveredPeer[];
  onConnectAddr?: (addr: string, pin?: string | null, label?: string) => void;
  onConnectManual: () => void;
  onConnectPeerId: () => void;
  onAddSelfHosted: () => void;
  onConnectSelfHostedRoom: () => void;
}

export function AddDeviceModal(props: AddDeviceModalProps) {
  const {
    open,
    initialTab = "peer_id",
    onClose,
    t,
    language = "zh-CN",
    isMobile,
    account,
    cloudNodes = [],
    onPollCloudNodes,
    onConnectEnrolledNode,
    onShowToast,
    privateCloud,
    privateNodeInput,
    setPrivateNodeInput,
    privateKeyInput,
    setPrivateKeyInput,
    privateBusy,
    onSavePrivateCloud,
    onCopyPeerId,
    onSyncAccountDevices,
    peerIdInput,
    setPeerIdInput,
    manualAddr,
    setManualAddr,
    pinInput,
    setPinInput,
    connecting,
    scanning,
    officialNodes,
    selectedOfficialNodeId,
    setSelectedOfficialNodeId,
    selfHostedNodes,
    selectedSelfHostedId,
    setSelectedSelfHostedId,
    shNameInput,
    setShNameInput,
    shUrlInput,
    setShUrlInput,
    shPubkeyInput,
    setShPubkeyInput,
    shKeyInput,
    setShKeyInput,
    shRoomInput,
    setShRoomInput,
    shLinkModeInput = "auto",
    setShLinkModeInput,
    onOpenQrScanner,
    onOpenAuthModal,
    onScanLan,
    discoveredPeers,
    onConnectAddr,
    onConnectManual,
    onConnectPeerId,
    onAddSelfHosted,
    onConnectSelfHostedRoom,
  } = props;

  const [tab, setTab] = useState<AddDeviceTab>(initialTab);
  const [localDiscovered, setLocalDiscovered] = useState<DiscoveredPeer[]>([]);
  const [localScanning, setLocalScanning] = useState(false);
  const [editingPrivateNode, setEditingPrivateNode] = useState(false);
  const [linuxPresetName, setLinuxPresetName] = useState("");
  const [linuxInstallMode, setLinuxInstallMode] = useState<"server" | "desktop" | "user">("server");
  const [linuxMirror, setLinuxMirror] = useState<"cn" | "intl">(() =>
    language.toLowerCase().startsWith("zh-cn") ? "cn" : "intl"
  );
  const [linuxAllowMcp, setLinuxAllowMcp] = useState(false);
  const [enrollTokenView, setEnrollTokenView] = useState<DeviceEnrollTokenView | null>(null);
  const [mintingToken, setMintingToken] = useState(false);
  const [legacyTokenUnsupported, setLegacyTokenUnsupported] = useState(false);
  const [tokenError, setTokenError] = useState<string | null>(null);
  const [nowTickMs, setNowTickMs] = useState(() => Date.now());
  const [newlyOnlineNode, setNewlyOnlineNode] = useState<MeshNodeSummary | null>(null);
  const baselineOnlineIdsRef = useRef<Set<string> | null>(null);

  const mintEnrollToken = useCallback(
    async (customName?: string, allowMcpOverride?: boolean) => {
      if (!account?.signed_in) return;
      setMintingToken(true);
      setTokenError(null);
      try {
        const res = await remoteApi.createDeviceEnrollToken(
          customName !== undefined ? customName : linuxPresetName,
          allowMcpOverride !== undefined ? allowMcpOverride : linuxAllowMcp
        );
        setEnrollTokenView(res);
        setLegacyTokenUnsupported(false);
        setNewlyOnlineNode(null);
        baselineOnlineIdsRef.current = new Set(
          cloudNodes.filter((n) => n.online).map((n) => n.device_id)
        );
      } catch (err) {
        const msg = String(err);
        if (msg.includes("create_device_enroll_token") && msg.toLowerCase().includes("not found")) {
          setLegacyTokenUnsupported(true);
          setEnrollTokenView(null);
        } else {
          setTokenError(msg);
        }
      } finally {
        setMintingToken(false);
      }
    },
    [account?.signed_in, cloudNodes, linuxAllowMcp, linuxPresetName]
  );

  useEffect(() => {
    if (!open) {
      baselineOnlineIdsRef.current = null;
      setNewlyOnlineNode(null);
      return;
    }
    setTab(initialTab);
    setEditingPrivateNode(false);
    setLinuxMirror(language.toLowerCase().startsWith("zh-cn") ? "cn" : "intl");
  }, [open, initialTab, language]);

  useEffect(() => {
    if (!open || tab !== "linux" || !account?.signed_in) return;
    const expired = !enrollTokenView || enrollTokenView.expires_at_ms <= Date.now() + 15_000;
    if (expired && !mintingToken && !legacyTokenUnsupported && !tokenError) {
      void mintEnrollToken();
    }
  }, [
    open,
    tab,
    account?.signed_in,
    enrollTokenView,
    mintingToken,
    legacyTokenUnsupported,
    tokenError,
    mintEnrollToken,
  ]);

  useEffect(() => {
    if (!open || tab !== "linux") return;
    const timer = window.setInterval(() => setNowTickMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [open, tab]);

  useEffect(() => {
    if (!open || tab !== "linux" || !account?.signed_in || !onPollCloudNodes) return;
    if (!baselineOnlineIdsRef.current) {
      baselineOnlineIdsRef.current = new Set(
        cloudNodes.filter((n) => n.online).map((n) => n.device_id)
      );
    }
    const pollId = window.setInterval(() => {
      void onPollCloudNodes()
        .then((latest) => {
          const base = baselineOnlineIdsRef.current;
          if (!base) return;
          const fresh = latest.find(
            (n) =>
              n.online &&
              !base.has(n.device_id) &&
              (n.os_platform.toLowerCase().includes("linux") ||
                n.node_kind === "linux_server" ||
                n.node_kind === "linux_desktop")
          );
          if (fresh) {
            setNewlyOnlineNode(fresh);
          }
        })
        .catch(() => {});
    }, 2500);
    return () => window.clearInterval(pollId);
  }, [open, tab, account?.signed_in, onPollCloudNodes, cloudNodes]);

  useEffect(() => {
    if (!open || tab !== "linux" || !baselineOnlineIdsRef.current) return;
    const base = baselineOnlineIdsRef.current;
    const fresh = cloudNodes.find(
      (n) =>
        n.online &&
        !base.has(n.device_id) &&
        (n.os_platform.toLowerCase().includes("linux") ||
          n.node_kind === "linux_server" ||
          n.node_kind === "linux_desktop")
    );
    if (fresh) {
      setNewlyOnlineNode(fresh);
    }
  }, [open, tab, cloudNodes]);

  const mirrorOrigin =
    linuxMirror === "cn" ? "https://yc.kukuvm.com" : "https://remote.kukuvm.com";
  const buildLinuxInstallCommand = (): string => {
    const scriptUrl = `${mirrorOrigin}/install.sh`;
    const args: string[] = [];
    if (linuxInstallMode === "server") {
      args.push("--agent", "--systemd");
    } else if (linuxInstallMode === "desktop") {
      args.push("--desktop", "--systemd");
    } else {
      args.push("--user", "--agent");
    }
    if (enrollTokenView?.enroll_token) {
      args.push("--token", enrollTokenView.enroll_token);
    }
    const trimmedName = linuxPresetName.trim();
    if (trimmedName) {
      args.push("--name", shellQuoteDouble(trimmedName));
    }
    if (linuxAllowMcp) {
      args.push("--allow-mcp");
    }
    if (
      account?.cloud_url &&
      !account.cloud_url.includes("api.kukuvm.com") &&
      !account.cloud_url.includes("cloud.kukuvm.com") &&
      !account.cloud_url.includes("control-remote.kukuvm.com")
    ) {
      args.push("--cloud-url", shellQuoteDouble(account.cloud_url));
    }
    const runner = linuxInstallMode === "user" ? "bash -s --" : "sudo bash -s --";
    return `curl -fsSL ${scriptUrl} | ${runner} ${args.join(" ")}`;
  };

  const remainingSecs = enrollTokenView
    ? Math.max(0, Math.floor((enrollTokenView.expires_at_ms - nowTickMs) / 1000))
    : 0;
  const remainingFmt = `${String(Math.floor(remainingSecs / 60)).padStart(2, "0")}:${String(
    remainingSecs % 60
  ).padStart(2, "0")}`;

  const effectiveDiscovered =
    discoveredPeers && discoveredPeers.length > 0 ? discoveredPeers : localDiscovered;
  const effectiveScanning = scanning || localScanning;

  const handleTriggerLanScan = useCallback(() => {
    if (isWebControllerRuntime() || localScanning) return;
    onScanLan();
    setLocalScanning(true);
    void remoteApi
      .scanLanHosts(650)
      .then((peers) => setLocalDiscovered(peers))
      .catch(() => {})
      .finally(() => setLocalScanning(false));
  }, [localScanning, onScanLan]);

  useEffect(() => {
    if (!open || tab !== "lan" || isWebControllerRuntime()) return;
    handleTriggerLanScan();
  }, [open, tab]);

  const handleSubmitPeerIdOrAddr = () => {
    const trimmed = peerIdInput.trim();
    if (!trimmed || connecting || privateBusy) return;
    if (/[.:a-zA-Z]/.test(trimmed)) {
      if (onConnectAddr) {
        onConnectAddr(trimmed, pinInput);
      } else {
        setManualAddr(trimmed);
        onConnectManual();
      }
      return;
    }
    onConnectPeerId();
  };

  if (!open) return null;

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 500,
          maxHeight: "90vh",
          overflowY: "auto",
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 12,
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ fontSize: 15.5, fontWeight: 700 }}>{t("mobile.addDeviceModalTitle")}</div>
          <button type="button" className="kr-btn" onClick={onClose}>
            {t("app.cancel")}
          </button>
        </div>

        {/* 4-Mode Segmented Tabs: Peer ID | 1-Click Linux | LAN / IP | Official Account / QR */}
        <div
          style={{
            display: "grid",
            gridTemplateColumns: isMobile ? "1fr 1fr" : "repeat(4, 1fr)",
            gap: 6,
          }}
        >
          <button
            type="button"
            className={`kr-btn ${tab === "peer_id" ? "primary" : ""}`}
            style={{ fontSize: 12, padding: "0 6px" }}
            onClick={() => setTab("peer_id")}
          >
            {t("hosts.addTabPeerId")}
          </button>
          <button
            type="button"
            className={`kr-btn ${tab === "linux" ? "primary" : ""}`}
            style={{ fontSize: 12, padding: "0 6px" }}
            onClick={() => setTab("linux")}
          >
            {t("linuxEnroll.tabTitle")}
          </button>
          <button
            type="button"
            className={`kr-btn ${tab === "lan" ? "primary" : ""}`}
            style={{ fontSize: 12, padding: "0 6px" }}
            onClick={() => setTab("lan")}
          >
            {t("hosts.addTabLan")}
          </button>
          <button
            type="button"
            className={`kr-btn ${tab === "account" ? "primary" : ""}`}
            style={{ fontSize: 12, padding: "0 6px" }}
            onClick={() => setTab("account")}
          >
            {t("hosts.addTabAccount")}
          </button>
        </div>

        {/* ================= TAB 2: ONE-CLICK LINUX INSTALL & AUTO-ONLINE ================= */}
        {tab === "linux" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {!account?.signed_in ? (
              <div
                style={{
                  padding: 12,
                  borderRadius: 10,
                  border: "1px solid var(--accent-border)",
                  background: "var(--accent-soft)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 13, fontWeight: 700 }}>{t("hosts.signInPromptTitle")}</div>
                <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                  {t("linuxEnroll.cardDesc")}
                </div>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ flex: 1 }}
                    onClick={() => {
                      onClose();
                      onOpenAuthModal(isMobile ? "login" : "qr");
                    }}
                  >
                    {isMobile ? t("app.modeLogin") : t("kuku.modeQrTab")}
                  </button>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ flex: 1 }}
                    onClick={() => {
                      onClose();
                      onOpenAuthModal("register");
                    }}
                  >
                    {t("app.modeRegister")}
                  </button>
                </div>
              </div>
            ) : (
              <>
                <div
                  style={{
                    padding: "11px 12px",
                    borderRadius: 10,
                    background: "var(--bg-elevated)",
                    border: "1px solid var(--border-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                    <div style={{ fontSize: 13.5, fontWeight: 700 }}>{t("linuxEnroll.cardTitle")}</div>
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      {enrollTokenView && (
                        <span
                          style={{
                            fontSize: 11,
                            fontWeight: 600,
                            padding: "2px 8px",
                            borderRadius: 999,
                            background:
                              remainingSecs > 0
                                ? "rgba(16, 185, 129, 0.14)"
                                : "rgba(239, 68, 68, 0.14)",
                            color:
                              remainingSecs > 0 ? "var(--online-text)" : "var(--danger, #ef4444)",
                          }}
                        >
                          {remainingSecs > 0
                            ? t("linuxEnroll.tokenValidBadge", { time: remainingFmt })
                            : t("linuxEnroll.tokenExpiredBadge")}
                        </span>
                      )}
                      {!legacyTokenUnsupported && (
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11 }}
                          disabled={mintingToken}
                          onClick={() => void mintEnrollToken()}
                        >
                          {t("linuxEnroll.refreshTokenBtn")}
                        </button>
                      )}
                    </div>
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                    {t("linuxEnroll.cardDesc")}
                  </div>

                  {/* Mode selector */}
                  <div style={{ display: "grid", gridTemplateColumns: "repeat(3, 1fr)", gap: 6 }}>
                    {(
                      [
                        ["server", "linuxEnroll.modeServer"],
                        ["desktop", "linuxEnroll.modeDesktop"],
                        ["user", "linuxEnroll.modeUser"],
                      ] as const
                    ).map(([mKey, labelKey]) => (
                      <button
                        key={mKey}
                        type="button"
                        className={`kr-btn ${linuxInstallMode === mKey ? "primary" : ""}`}
                        style={{ fontSize: 11.5, padding: "0 6px", height: 30, minHeight: 30 }}
                        onClick={() => setLinuxInstallMode(mKey)}
                      >
                        {t(labelKey)}
                      </button>
                    ))}
                  </div>

                  {/* Mirror selector */}
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                    <button
                      type="button"
                      className={`kr-btn ${linuxMirror === "cn" ? "primary" : ""}`}
                      style={{ fontSize: 11.5, height: 28, minHeight: 28 }}
                      onClick={() => setLinuxMirror("cn")}
                    >
                      {t("linuxEnroll.mirrorCn")}
                    </button>
                    <button
                      type="button"
                      className={`kr-btn ${linuxMirror === "intl" ? "primary" : ""}`}
                      style={{ fontSize: 11.5, height: 28, minHeight: 28 }}
                      onClick={() => setLinuxMirror("intl")}
                    >
                      {t("linuxEnroll.mirrorGlobal")}
                    </button>
                  </div>

                  {/* Optional Device Name */}
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <span style={{ fontSize: 11.5, color: "var(--text-secondary)", fontWeight: 600 }}>
                      {t("linuxEnroll.nameLabel")}
                    </span>
                    <input
                      className="kr-input"
                      value={linuxPresetName}
                      onChange={(e) => setLinuxPresetName(e.target.value)}
                      placeholder={t("linuxEnroll.namePlaceholder")}
                    />
                  </div>

                  {/* Optional MCP toggle */}
                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      fontSize: 12,
                      color: "var(--text-strong)",
                      cursor: "pointer",
                      userSelect: "none",
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={linuxAllowMcp}
                      onChange={(e) => {
                        const nextVal = e.target.checked;
                        setLinuxAllowMcp(nextVal);
                        if (!legacyTokenUnsupported) {
                          void mintEnrollToken(linuxPresetName, nextVal);
                        }
                      }}
                    />
                    <span>{t("linuxEnroll.allowMcpLabel")}</span>
                  </label>

                  {legacyTokenUnsupported && (
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "var(--text-secondary)",
                        padding: "6px 8px",
                        borderRadius: 7,
                        background: "var(--accent-soft)",
                      }}
                    >
                      {t("linuxEnroll.legacyCoreFallbackHint")}
                    </div>
                  )}
                  {tokenError && (
                    <div style={{ fontSize: 11.5, color: "var(--danger, #ef4444)" }}>
                      {tokenError}
                    </div>
                  )}

                  {/* Generated 1-liner terminal box */}
                  <div
                    style={{
                      padding: "10px 11px",
                      borderRadius: 9,
                      background: "#0b0d14",
                      border: "1px solid rgba(139, 92, 246, 0.35)",
                      color: "#e2e8f0",
                      fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
                      fontSize: 11.5,
                      lineHeight: 1.55,
                      wordBreak: "break-all",
                      userSelect: "all",
                    }}
                  >
                    {mintingToken && !enrollTokenView
                      ? t("linuxEnroll.mintingHint")
                      : buildLinuxInstallCommand()}
                  </div>

                  <button
                    type="button"
                    className="kr-btn primary"
                    disabled={mintingToken && !enrollTokenView && !legacyTokenUnsupported}
                    onClick={() => {
                      const cmd = buildLinuxInstallCommand();
                      void navigator.clipboard?.writeText(cmd).then(() => {
                        onShowToast?.(t("linuxEnroll.copiedCmdToast"));
                      });
                    }}
                  >
                    {t("linuxEnroll.copyCmdBtn")}
                  </button>

                  {newlyOnlineNode ? (
                    <div
                      style={{
                        padding: "10px 12px",
                        borderRadius: 9,
                        background: "rgba(16, 185, 129, 0.14)",
                        border: "1px solid rgba(16, 185, 129, 0.45)",
                        display: "flex",
                        flexDirection: "column",
                        gap: 8,
                      }}
                    >
                      <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--online-text)" }}>
                        ✓ {t("linuxEnroll.onlineTitle", { name: newlyOnlineNode.display_name })}
                      </div>
                      {onConnectEnrolledNode && (
                        <div style={{ display: "flex", gap: 8 }}>
                          <button
                            type="button"
                            className="kr-btn primary"
                            style={{ flex: 1 }}
                            onClick={() => onConnectEnrolledNode(newlyOnlineNode, true)}
                          >
                            {t("linuxEnroll.openTerminalBtn")}
                          </button>
                          {newlyOnlineNode.node_kind !== "linux_server" && (
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ flex: 1 }}
                              onClick={() => onConnectEnrolledNode(newlyOnlineNode, false)}
                            >
                              {t("linuxEnroll.openControlBtn")}
                            </button>
                          )}
                        </div>
                      )}
                    </div>
                  ) : (
                    enrollTokenView && (
                      <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                        ● {t("linuxEnroll.waitingHint")}
                      </div>
                    )
                  )}
                </div>

                {/* Secondary path: Terminal QR Code / Pairing URI (`sudo kuku login`) */}
                <div
                  style={{
                    padding: "10px 12px",
                    borderRadius: 10,
                    border: "1px solid var(--border-subtle)",
                    background: "var(--bg-elevated)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                  }}
                >
                  <div style={{ minWidth: 0, flex: 1 }}>
                    <div style={{ fontSize: 12.5, fontWeight: 700 }}>{t("linuxEnroll.cliQrTitle")}</div>
                    <div style={{ fontSize: 11, color: "var(--text-secondary)", marginTop: 2, lineHeight: 1.4 }}>
                      {t("linuxEnroll.cliQrDesc")}
                    </div>
                  </div>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ flexShrink: 0, fontSize: 12 }}
                    onClick={() => {
                      onClose();
                      onOpenQrScanner();
                    }}
                  >
                    {t("linuxEnroll.cliQrActionBtn")}
                  </button>
                </div>
              </>
            )}
          </div>
        )}

        {/* ================= TAB 1: PASSWORD / 9-DIGIT PEER ID CONNECT (OFFICIAL + LAN + PRIVATE) ================= */}
        {tab === "peer_id" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {privateCloud?.peer_code && (
              <div
                style={{
                  padding: "8px 11px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--accent-border)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  {t("hosts.localPeerCodeLabel")}
                </span>
                <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                  <strong
                    style={{
                      fontSize: 14,
                      letterSpacing: "0.05em",
                      fontFamily: "ui-monospace, SFMono-Regular, monospace",
                      color: "var(--text-strong)",
                    }}
                  >
                    {privateCloud.peer_code.replace(/(\d{3})(?=\d)/g, "$1 ")}
                  </strong>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11 }}
                    onClick={() => onCopyPeerId(privateCloud.peer_code)}
                  >
                    {t("hosts.copyPeerIdBtn")}
                  </button>
                </div>
              </div>
            )}

            {/* Target 9-Digit Peer ID / LAN IP / Hostname + Security Code / Custom Password */}
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                {t("hosts.connectByPeerIdTitle")}
              </div>
              <input
                className="kr-input"
                value={peerIdInput}
                onChange={(e) => setPeerIdInput(e.target.value)}
                placeholder={t("hosts.peerIdPlaceholder")}
                style={{ fontFamily: "ui-monospace, SFMono-Regular, monospace", fontSize: 13.5 }}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && peerIdInput.trim() && !connecting) {
                    handleSubmitPeerIdOrAddr();
                  }
                }}
              />
              <input
                className="kr-input"
                type="password"
                value={pinInput}
                onChange={(e) => setPinInput(e.target.value)}
                placeholder={t("hosts.privatePinPlaceholder")}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && peerIdInput.trim() && !connecting) {
                    handleSubmitPeerIdOrAddr();
                  }
                }}
              />
              <button
                type="button"
                className="kr-btn primary"
                disabled={connecting || privateBusy || !peerIdInput.trim()}
                onClick={handleSubmitPeerIdOrAddr}
              >
                {connecting ? t("hosts.connectingBtn") : t("hosts.connectByPeerIdAction")}
              </button>
            </div>

            {/* Optional Self-Hosted Private Cloud Node Status or Collapsible Setup */}
            {privateCloud?.enabled && !editingPrivateNode ? (
              <div
                style={{
                  padding: "8px 11px",
                  borderRadius: 9,
                  background: "rgba(16, 185, 129, 0.1)",
                  border: "1px solid rgba(16, 185, 129, 0.35)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <div style={{ minWidth: 0, flex: 1, display: "flex", alignItems: "center", gap: 6 }}>
                  <span
                    style={{
                      width: 7,
                      height: 7,
                      borderRadius: 999,
                      background: "var(--online)",
                      flexShrink: 0,
                    }}
                  />
                  <span
                    style={{
                      fontSize: 11.5,
                      color: "var(--online-text)",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {t("hosts.privateNodeConnectedShort", { url: privateCloud.ws_url ?? "" })}
                  </span>
                </div>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11, flexShrink: 0 }}
                  onClick={() => setEditingPrivateNode(true)}
                >
                  {t("hosts.privateNodeEditBtn")}
                </button>
              </div>
            ) : (
              <details
                open={editingPrivateNode || Boolean(privateNodeInput.trim())}
                style={{ borderTop: "1px solid var(--border-subtle)", paddingTop: 8 }}
              >
                <summary className="kr-details-toggle">
                  <span style={{ fontSize: 11.5 }}>{t("hosts.optionalPrivateNodeSummary")}</span>
                  <span>▾</span>
                </summary>
                <div
                  style={{
                    marginTop: 8,
                    padding: "10px 11px",
                    borderRadius: 9,
                    background: "var(--bg-elevated)",
                    border: "1px solid var(--border-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                  }}
                >
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                    {t("hosts.privateNodeSetupHint")}
                  </div>
                  <input
                    className="kr-input"
                    value={privateNodeInput}
                    onChange={(e) => setPrivateNodeInput(e.target.value)}
                    placeholder={t("hosts.privateNodePlaceholder")}
                  />
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="kr-input"
                      type="password"
                      style={{ flex: 1 }}
                      value={privateKeyInput}
                      onChange={(e) => setPrivateKeyInput(e.target.value)}
                      placeholder={t("hosts.privateKeyPlaceholder")}
                    />
                    <button
                      type="button"
                      className="kr-btn"
                      disabled={privateBusy || !privateNodeInput.trim()}
                      onClick={() => {
                        onSavePrivateCloud();
                        setEditingPrivateNode(false);
                      }}
                    >
                      {privateBusy ? t("hosts.connectingBtn") : t("hosts.privateCloudSaveBtn")}
                    </button>
                  </div>
                  <details style={{ borderTop: "1px solid var(--border-subtle)", paddingTop: 6 }}>
                    <summary className="kr-details-toggle">
                      <span style={{ fontSize: 11.5 }}>{t("relayDeploy.inlineToggleTitle")}</span>
                      <span>▾</span>
                    </summary>
                    <div style={{ marginTop: 8 }}>
                      <SelfHostedRelayQuickDeployCard
                        t={t}
                        language={language}
                        syncedAccessKey={privateKeyInput}
                        onSyncAccessKey={setPrivateKeyInput}
                        onShowToast={onShowToast}
                        compact
                      />
                    </div>
                  </details>
                </div>
              </details>
            )}
          </div>
        )}

        {/* ================= TAB 3: LAN SCAN & MANUAL IP:PORT / HOSTNAME ================= */}
        {tab === "lan" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                {t("hosts.lanDirectFormTitle")}
              </span>
              {!isWebControllerRuntime() && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 27, minHeight: 27, padding: "0 10px", fontSize: 11.5 }}
                  disabled={effectiveScanning}
                  onClick={handleTriggerLanScan}
                >
                  {effectiveScanning ? t("hosts.scanningBtn") : t("hosts.scanLanBtn")}
                </button>
              )}
            </div>

            {!isWebControllerRuntime() && effectiveDiscovered.length > 0 && (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  maxHeight: 168,
                  overflowY: "auto",
                }}
              >
                <div style={{ fontSize: 11, fontWeight: 600, color: "var(--text-secondary)" }}>
                  {t("hosts.lanDiscoveredListTitle", { count: effectiveDiscovered.length })}
                </div>
                {effectiveDiscovered.map((peer) => (
                  <button
                    key={`${peer.beacon.host_id}:${peer.addr}`}
                    type="button"
                    className="kr-btn"
                    disabled={connecting}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      height: "auto",
                      minHeight: 34,
                      padding: "6px 10px",
                      textAlign: "left",
                    }}
                    onClick={() => {
                      setManualAddr(peer.addr);
                      if (onConnectAddr) {
                        onConnectAddr(peer.addr, pinInput, peer.beacon.host_name);
                      }
                    }}
                  >
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div
                        style={{
                          fontSize: 12.5,
                          fontWeight: 600,
                          color: "var(--text-strong)",
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                      >
                        {peer.beacon.host_name}
                      </div>
                      <div
                        style={{
                          fontSize: 11,
                          color: "var(--text-secondary)",
                          fontFamily: "ui-monospace, SFMono-Regular, monospace",
                        }}
                      >
                        {peer.addr} · {peer.beacon.platform}
                      </div>
                    </div>
                    <span style={{ fontSize: 11.5, fontWeight: 600, color: "var(--accent-text)", flexShrink: 0 }}>
                      {t("hosts.connectBtn")}
                    </span>
                  </button>
                ))}
              </div>
            )}

            <input
              className="kr-input"
              value={manualAddr}
              onChange={(e) => setManualAddr(e.target.value)}
              placeholder={t("hosts.manualAddrPlaceholder")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && manualAddr.trim() && !connecting) {
                  onConnectManual();
                }
              }}
            />
            <input
              className="kr-input"
              type="password"
              value={pinInput}
              onChange={(e) => setPinInput(e.target.value)}
              placeholder={t("hosts.pinPlaceholder")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && manualAddr.trim() && !connecting) {
                  onConnectManual();
                }
              }}
            />
            <button
              type="button"
              className="kr-btn primary"
              disabled={connecting || !manualAddr.trim()}
              onClick={onConnectManual}
            >
              {connecting ? t("hosts.connectingBtn") : t("hosts.connectBtn")}
            </button>

            <details style={{ borderTop: "1px solid var(--border-subtle)", paddingTop: 10 }}>
              <summary className="kr-details-toggle">
                <span>{t("hosts.relaySectionTitle")}</span>
                <span>▾</span>
              </summary>
              <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 8 }}>
                {officialNodes.length > 0 && (
                  <select
                    className="kr-input"
                    value={selectedOfficialNodeId}
                    onChange={(e) => setSelectedOfficialNodeId(e.target.value)}
                  >
                    <option value="">{t("hosts.officialNodeAuto")}</option>
                    {officialNodes.map((node) => (
                      <option key={node.node_id} value={node.node_id}>
                        {node.display_name} ({node.region}) ·{" "}
                        {node.supports_http_tunnel ? "WSS + HTTPS" : "WSS"}
                      </option>
                    ))}
                  </select>
                )}
                <select
                  className="kr-input"
                  value={selectedSelfHostedId}
                  onChange={(e) => setSelectedSelfHostedId(e.target.value)}
                >
                  <option value="">{t("hosts.selfHostedDisabledOpt")}</option>
                  {selfHostedNodes.map((sh) => (
                    <option key={sh.id} value={sh.id}>
                      {sh.name} ({sh.link_mode && sh.link_mode !== "auto" && sh.https_url ? sh.https_url : sh.ws_url})
                    </option>
                  ))}
                </select>
                <details
                  style={{
                    padding: "6px 8px",
                    borderRadius: 8,
                    border: "1px solid var(--border-subtle)",
                    background: "var(--bg-surface)",
                  }}
                >
                  <summary className="kr-details-toggle">
                    <span style={{ fontSize: 11.5 }}>{t("relayDeploy.inlineToggleTitle")}</span>
                    <span>▾</span>
                  </summary>
                  <div style={{ marginTop: 8 }}>
                    <SelfHostedRelayQuickDeployCard
                      t={t}
                      language={language}
                      syncedAccessKey={shKeyInput}
                      onSyncAccessKey={setShKeyInput}
                      onShowToast={onShowToast}
                      compact
                    />
                  </div>
                </details>
                <input
                  className="kr-input"
                  value={shNameInput}
                  onChange={(e) => setShNameInput(e.target.value)}
                  placeholder={t("hosts.selfHostedNamePlaceholder")}
                />
                <input
                  className="kr-input"
                  value={shUrlInput}
                  onChange={(e) => {
                    const nextVal = e.target.value;
                    setShUrlInput(nextVal);
                    if (
                      setShLinkModeInput &&
                      nextVal.trim().toLowerCase().startsWith("https://") &&
                      shLinkModeInput === "auto"
                    ) {
                      setShLinkModeInput("https_stream");
                    }
                  }}
                  placeholder={t("hosts.selfHostedUrlPlaceholder")}
                />
                {isWebControllerRuntime() && setShLinkModeInput && (
                  <select
                    className="kr-input"
                    value={shLinkModeInput}
                    onChange={(e) => setShLinkModeInput(e.target.value as RelayLinkMode)}
                  >
                    <option value="auto">{t("hosts.relayLinkModeAuto")}</option>
                    <option value="https_stream">{t("hosts.relayLinkModeHttpsStream")}</option>
                    <option value="https_poll">{t("hosts.relayLinkModeHttpsPoll")}</option>
                  </select>
                )}
                <input
                  className="kr-input"
                  value={shPubkeyInput}
                  onChange={(e) => setShPubkeyInput(e.target.value)}
                  placeholder={t("hosts.selfHostedPubkeyPlaceholder")}
                />
                <div style={{ display: "flex", gap: 6 }}>
                  <input
                    className="kr-input"
                    type="password"
                    value={shKeyInput}
                    onChange={(e) => setShKeyInput(e.target.value)}
                    placeholder={t("hosts.selfHostedKeyPlaceholder")}
                  />
                  <button type="button" className="kr-btn" onClick={onAddSelfHosted}>
                    {t("hosts.addSelfHostedBtn")}
                  </button>
                </div>
                {(selectedSelfHostedId || shUrlInput.trim()) && (
                  <div style={{ display: "flex", gap: 6 }}>
                    <input
                      className="kr-input"
                      value={shRoomInput}
                      onChange={(e) => setShRoomInput(e.target.value)}
                      placeholder={t("hosts.selfHostedRoomPlaceholder")}
                    />
                    <button
                      type="button"
                      className="kr-btn primary"
                      disabled={connecting || !shRoomInput.trim()}
                      onClick={onConnectSelfHostedRoom}
                    >
                      {t("hosts.connectRoomBtn")}
                    </button>
                  </div>
                )}
              </div>
            </details>
          </div>
        )}

        {/* ================= TAB 4: OFFICIAL CLOUD ACCOUNT AUTO-SYNC & CLI QR PAIRING ================= */}
        {tab === "account" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div
              style={{
                padding: 12,
                borderRadius: 10,
                border: "1px solid var(--accent-border)",
                background: "var(--accent-soft)",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 10,
              }}
            >
              <div style={{ minWidth: 0, flex: 1 }}>
                <div style={{ fontSize: 13, fontWeight: 700 }}>
                  {isMobile ? t("kuku.qrScanDesktopBtn") : t("linuxEnroll.cliQrTitle")}
                </div>
                <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2, lineHeight: 1.4 }}>
                  {isMobile ? t("kuku.qrScanDesktopDesc") : t("linuxEnroll.cliQrDesc")}
                </div>
              </div>
              <button
                type="button"
                className="kr-btn primary"
                style={{ flexShrink: 0 }}
                onClick={() => {
                  onClose();
                  onOpenQrScanner();
                }}
              >
                {isMobile ? t("kuku.modeQrTab") : t("linuxEnroll.cliQrActionBtn")}
              </button>
            </div>

            {account?.signed_in ? (
              <div
                style={{
                  padding: 12,
                  borderRadius: 10,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 13.5, fontWeight: 700 }}>{t("hosts.accountSyncedTitle")}</div>
                <div style={{ fontSize: 12.5, fontWeight: 600, color: "var(--online-text)" }}>
                  {account.display_name ?? account.email}
                </div>
                <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
                  {t("hosts.accountSyncedDesc")}
                </div>
                <button
                  type="button"
                  className="kr-btn primary"
                  onClick={() => {
                    onSyncAccountDevices();
                    onClose();
                  }}
                >
                  {t("hosts.cloudRefreshBtn")}
                </button>
              </div>
            ) : (
              <div
                style={{
                  padding: 12,
                  borderRadius: 10,
                  border: "1px solid var(--accent-border)",
                  background: "var(--accent-soft)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 13, fontWeight: 700 }}>{t("hosts.signInPromptTitle")}</div>
                <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                  {t("hosts.signInPromptDesc")}
                </div>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ flex: 1 }}
                    onClick={() => {
                      onClose();
                      onOpenAuthModal(isMobile ? "login" : "qr");
                    }}
                  >
                    {isMobile ? t("app.modeLogin") : t("kuku.modeQrTab")}
                  </button>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ flex: 1 }}
                    onClick={() => {
                      onClose();
                      onOpenAuthModal("register");
                    }}
                  >
                    {t("app.modeRegister")}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

export interface LivePendingAuthState {
  attemptId: string;
  hostId: string;
  hostName: string;
  requestId: string;
  timeoutSecs: number;
  expiresAtMs: number;
  credentialAccepted: boolean;
  manualApprovalActive: boolean;
}

interface PinPromptModalProps {
  pinPrompt: {
    label: string;
    addr?: string;
    meshNode?: MeshNodeSummary;
    meshTargetId?: string;
    meshDest?: "window" | "wall" | "transfer" | "terminal" | "none";
    retryWithPin?: (pin: string) => void;
    livePending?: LivePendingAuthState;
  } | null;
  pinPromptInput: string;
  setPinPromptInput: (v: string) => void;
  submitting?: boolean;
  errorMessage?: string | null;
  onClearError?: () => void;
  onCancel: () => void;
  onConfirm: (trustDevice?: boolean) => void;
  t: (key: string, params?: Record<string, string | number>) => string;
}

export function PinPromptModal({
  pinPrompt,
  pinPromptInput,
  setPinPromptInput,
  submitting = false,
  errorMessage = null,
  onClearError,
  onCancel,
  onConfirm,
  t,
}: PinPromptModalProps) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [trustDevice, setTrustDevice] = useState(true);

  useEffect(() => {
    if (!pinPrompt?.livePending) return;
    setNowMs(Date.now());
    setTrustDevice(true);
    const id = window.setInterval(() => setNowMs(Date.now()), 500);
    return () => window.clearInterval(id);
  }, [pinPrompt?.livePending?.attemptId, pinPrompt?.livePending?.expiresAtMs]);

  if (!pinPrompt) return null;

  const live = pinPrompt.livePending;
  const secLeft = live ? Math.max(0, Math.ceil((live.expiresAtMs - nowMs) / 1000)) : 0;
  const showCredentialInput = live ? live.credentialAccepted : true;

  return (
    <div className="kr-modal-backdrop" onClick={onCancel}>
      <div
        className="kr-card"
        style={{ width: 400, maxWidth: "94vw", display: "flex", flexDirection: "column", gap: 11 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ fontSize: 15, fontWeight: 700 }}>
            {live ? t("stage.authPendingTitle") : t("stage.pinModalTitle")}
          </div>
          <span style={{ fontSize: 12, color: "var(--text-muted)", fontWeight: 600 }}>
            {pinPrompt.label}
          </span>
        </div>

        {live && live.manualApprovalActive !== false && (
          <div
            style={{
              padding: "9px 11px",
              borderRadius: 9,
              background: "var(--accent-soft)",
              border: "1px solid var(--accent-border)",
              color: "var(--text-primary)",
              fontSize: 12.5,
              lineHeight: 1.5,
              display: "flex",
              alignItems: "center",
              gap: 8,
            }}
          >
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: 999,
                background: "#6366f1",
                boxShadow: "0 0 0 3px rgba(99, 102, 241, 0.2)",
                flexShrink: 0,
              }}
            />
            <span style={{ fontVariantNumeric: "tabular-nums" }}>
              {t("stage.authPendingBanner", { sec: secLeft })}
            </span>
          </div>
        )}

        {showCredentialInput && (
          <>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
              {live ? t("stage.authPendingInputHint") : `${pinPrompt.label} · ${t("stage.pinModalHint")}`}
            </div>
            <input
              autoFocus
              className="kr-input"
              type="password"
              disabled={submitting}
              value={pinPromptInput}
              onChange={(e) => {
                if (errorMessage) onClearError?.();
                setPinPromptInput(e.target.value);
              }}
              placeholder={t("stage.authDualCodePlaceholder")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && pinPromptInput.trim() && !submitting) {
                  onConfirm(trustDevice);
                }
              }}
            />
            {live && (
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                  fontSize: 11.5,
                  color: "var(--text-secondary)",
                  cursor: "pointer",
                }}
              >
                <input
                  type="checkbox"
                  checked={trustDevice}
                  onChange={(e) => setTrustDevice(e.target.checked)}
                />
                <span>{t("stage.authTrustDeviceLabel")}</span>
              </label>
            )}
          </>
        )}

        {errorMessage && (
          <div
            style={{
              padding: "7px 10px",
              borderRadius: 8,
              background: "var(--danger-soft)",
              border: "1px solid var(--danger-border)",
              color: "var(--danger-text)",
              fontSize: 12,
              lineHeight: 1.45,
            }}
          >
            {errorMessage}
          </div>
        )}

        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 2 }}>
          <button type="button" className="kr-btn" onClick={onCancel}>
            {t("app.cancel")}
          </button>
          {showCredentialInput && (
            <button
              type="button"
              className="kr-btn primary"
              disabled={submitting || !pinPromptInput.trim()}
              onClick={() => onConfirm(trustDevice)}
            >
              {submitting ? t("hosts.connectingBtn") : t("stage.pinConfirmBtn")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

export interface VmSwitchGuardState {
  host: ConnectedHostView;
  target: RemoteTargetSummary;
  runningOthers: RemoteTargetSummary[];
}

interface VmSwitchGuardModalProps {
  prompt: VmSwitchGuardState | null;
  onStopOthersAndStart: () => void;
  onStartAnyway: () => void;
  onCancel: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
}

export function VmSwitchGuardModal({
  prompt,
  onStopOthersAndStart,
  onStartAnyway,
  onCancel,
  t,
}: VmSwitchGuardModalProps) {
  if (!prompt) return null;
  const runningNames = prompt.runningOthers.map((tg) => tg.name).join("\u3001");
  return (
    <div className="kr-modal-backdrop" onClick={onCancel}>
      <div
        className="kr-card"
        style={{ width: 420, maxWidth: "100%", display: "flex", flexDirection: "column", gap: 12 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ fontSize: 15.5, fontWeight: 700 }}>{t("hosts.vmGuardTitle")}</div>
        <div style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.55 }}>
          {t("hosts.vmGuardDesc", {
            host: prompt.host.host_name,
            count: prompt.runningOthers.length,
            running: runningNames,
            target: prompt.target.name,
          })}
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <button type="button" className="kr-btn primary" onClick={onStopOthersAndStart}>
            {t("hosts.vmGuardStopOthersBtn", { target: prompt.target.name })}
          </button>
          <button type="button" className="kr-btn" onClick={onStartAnyway}>
            {t("hosts.vmGuardMultiBtn", { target: prompt.target.name })}
          </button>
          <button type="button" className="kr-btn" onClick={onCancel}>
            {t("hosts.vmGuardViewOnlyBtn")}
          </button>
        </div>
      </div>
    </div>
  );
}

export interface HostKeyChangedPromptState {
  hostId: string;
  hostLabel: string;
  oldFp: string;
  newFp: string;
}

interface HostKeyChangedModalProps {
  prompt: HostKeyChangedPromptState | null;
  busy: boolean;
  onRetrust: () => void;
  onCancel: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
}

/**
 * Explicit, user-confirmed TOFU re-trust dialog shown when a host presents an identity key that
 * differs from the locally pinned one (Zero Server-Trust: never re-pin silently).
 */
export function HostKeyChangedModal({
  prompt,
  busy,
  onRetrust,
  onCancel,
  t,
}: HostKeyChangedModalProps) {
  if (!prompt) return null;
  const fpRow = (label: string, fp: string, accent: boolean) => (
    <div style={{ display: "flex", justifyContent: "space-between", gap: 12, fontSize: 12.5 }}>
      <span style={{ color: "var(--text-secondary)" }}>{label}</span>
      <code
        style={{
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
          fontWeight: 700,
          letterSpacing: 0.5,
          color: accent ? "var(--danger, #d14343)" : "var(--text-primary)",
        }}
      >
        {fp}
      </code>
    </div>
  );
  return (
    <div className="kr-modal-backdrop" onClick={busy ? undefined : onCancel}>
      <div
        className="kr-card"
        role="alertdialog"
        aria-modal="true"
        style={{ width: 440, maxWidth: "100%", display: "flex", flexDirection: "column", gap: 12 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ fontSize: 15.5, fontWeight: 700 }}>{t("errors.hostKeyChangedTitle")}</div>
        <div style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.55 }}>
          {t("errors.hostKeyChangedDesc", { host: prompt.hostLabel })}
        </div>
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 6,
            padding: "10px 12px",
            borderRadius: 10,
            background: "var(--bg-subtle, rgba(127, 127, 127, 0.08))",
          }}
        >
          {fpRow(t("errors.hostKeyChangedPinnedFp"), prompt.oldFp, false)}
          {fpRow(t("errors.hostKeyChangedPresentedFp"), prompt.newFp, true)}
        </div>
        <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
          {t("errors.hostKeyChangedVerifyHint")}
        </div>
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button type="button" className="kr-btn" disabled={busy} onClick={onCancel}>
            {t("errors.hostKeyChangedCancelBtn")}
          </button>
          <button type="button" className="kr-btn primary" disabled={busy} onClick={onRetrust}>
            {t("errors.hostKeyChangedRetrustBtn")}
          </button>
        </div>
      </div>
    </div>
  );
}
