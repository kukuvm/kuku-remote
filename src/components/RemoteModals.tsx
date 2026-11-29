import { useEffect, useState } from "react";
import type {
  AccountSessionView,
  ConnectedHostView,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  RemoteTargetSummary,
  SelfHostedRelayNode,
} from "../types/remote";

export type AddDeviceTab = "peer_id" | "lan" | "account";

interface AddDeviceModalProps {
  open: boolean;
  initialTab?: AddDeviceTab;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  account: AccountSessionView | null;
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
  onOpenQrScanner: () => void;
  onOpenAuthModal: (mode: "qr" | "login" | "register" | "private") => void;
  onScanLan: () => void;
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
    isMobile,
    account,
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
    onOpenQrScanner,
    onOpenAuthModal,
    onScanLan,
    onConnectManual,
    onConnectPeerId,
    onAddSelfHosted,
    onConnectSelfHostedRoom,
  } = props;

  const [tab, setTab] = useState<AddDeviceTab>(initialTab);
  const [editingPrivateNode, setEditingPrivateNode] = useState(false);

  useEffect(() => {
    if (!open) return;
    setTab(initialTab);
    setEditingPrivateNode(false);
  }, [open, initialTab]);

  if (!open) return null;

  const hasReadyPrivateNode = Boolean(privateCloud?.enabled || privateNodeInput.trim());

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 460,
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

        {/* 3-Mode Segmented Tabs: Peer ID (Private Cloud) | LAN / IP | Official Account Sync */}
        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 6 }}>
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

        {/* ================= TAB 1: CONNECT BY 9-DIGIT PEER ID (PRIVATE CLOUD) ================= */}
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

            {/* Self-Hosted Private Cloud Node Status or Inline Setup */}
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
              <div
                style={{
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
              </div>
            )}

            {/* Target 9-Digit Peer ID + Security Code */}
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
                  if (e.key === "Enter" && peerIdInput.trim() && hasReadyPrivateNode && !connecting) {
                    onConnectPeerId();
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
                  if (e.key === "Enter" && peerIdInput.trim() && hasReadyPrivateNode && !connecting) {
                    onConnectPeerId();
                  }
                }}
              />
              <button
                type="button"
                className="kr-btn primary"
                disabled={connecting || privateBusy || !peerIdInput.trim() || !hasReadyPrivateNode}
                onClick={onConnectPeerId}
              >
                {connecting ? t("hosts.connectingBtn") : t("hosts.connectByPeerIdAction")}
              </button>
            </div>
          </div>
        )}

        {/* ================= TAB 2: LAN SCAN & MANUAL IP:PORT ================= */}
        {tab === "lan" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                {t("hosts.discoveredLabel")} / IP
              </span>
              <button
                type="button"
                className="kr-btn"
                disabled={scanning}
                onClick={() => {
                  onScanLan();
                  onClose();
                }}
              >
                {scanning ? t("hosts.scanningBtn") : t("hosts.scanBtn")}
              </button>
            </div>
            <input
              className="kr-input"
              value={manualAddr}
              onChange={(e) => setManualAddr(e.target.value)}
              placeholder={t("hosts.manualAddrPlaceholder")}
            />
            <input
              className="kr-input"
              type="password"
              value={pinInput}
              onChange={(e) => setPinInput(e.target.value)}
              placeholder={t("hosts.pinPlaceholder")}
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
                    {officialNodes.map((on) => (
                      <option key={on.node_id} value={on.node_id}>
                        {on.display_name} ({on.region}) ✓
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
                      {sh.name} ({sh.ws_url})
                    </option>
                  ))}
                </select>
                <input
                  className="kr-input"
                  value={shNameInput}
                  onChange={(e) => setShNameInput(e.target.value)}
                  placeholder={t("hosts.selfHostedNamePlaceholder")}
                />
                <input
                  className="kr-input"
                  value={shUrlInput}
                  onChange={(e) => setShUrlInput(e.target.value)}
                  placeholder={t("hosts.selfHostedUrlPlaceholder")}
                />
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

        {/* ================= TAB 3: OFFICIAL CLOUD ACCOUNT AUTO-SYNC ================= */}
        {tab === "account" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {isMobile && (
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
                  <div style={{ fontSize: 13, fontWeight: 700 }}>{t("kuku.qrScanDesktopBtn")}</div>
                  <div style={{ fontSize: 11.5, color: "var(--text-secondary)", marginTop: 2, lineHeight: 1.4 }}>
                    {t("kuku.qrScanDesktopDesc")}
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
                  {t("kuku.modeQrTab")}
                </button>
              </div>
            )}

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

interface PinPromptModalProps {
  pinPrompt: {
    label: string;
    addr?: string;
    meshNode?: MeshNodeSummary;
    retryWithPin?: (pin: string) => void;
  } | null;
  pinPromptInput: string;
  setPinPromptInput: (v: string) => void;
  onCancel: () => void;
  onConfirm: () => void;
  t: (key: string) => string;
}

export function PinPromptModal({
  pinPrompt,
  pinPromptInput,
  setPinPromptInput,
  onCancel,
  onConfirm,
  t,
}: PinPromptModalProps) {
  if (!pinPrompt) return null;
  return (
    <div className="kr-modal-backdrop" onClick={onCancel}>
      <div
        className="kr-card"
        style={{ width: 360, maxWidth: "100%", display: "flex", flexDirection: "column", gap: 10 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ fontSize: 15, fontWeight: 700 }}>{t("stage.pinModalTitle")}</div>
        <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
          {pinPrompt.label} · {t("stage.pinModalHint")}
        </div>
        <input
          autoFocus
          className="kr-input"
          type="password"
          value={pinPromptInput}
          onChange={(e) => setPinPromptInput(e.target.value)}
          placeholder={t("hosts.pinPlaceholder")}
          onKeyDown={(e) => {
            if (e.key === "Enter" && pinPromptInput.trim()) onConfirm();
          }}
        />
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
          <button className="kr-btn" onClick={onCancel}>
            {t("app.cancel")}
          </button>
          <button className="kr-btn primary" disabled={!pinPromptInput.trim()} onClick={onConfirm}>
            {t("stage.pinConfirmBtn")}
          </button>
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
