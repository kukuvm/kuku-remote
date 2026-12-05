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
    scanning: _scanning,
    officialNodes: _officialNodes,
    selectedOfficialNodeId: _selectedOfficialNodeId,
    setSelectedOfficialNodeId: _setSelectedOfficialNodeId,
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
    onScanLan: _onScanLan,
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

            {/* Target 9-Digit Peer ID + Security Code / Custom Password */}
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
                  if (e.key === "Enter" && peerIdInput.trim() && !connecting) {
                    onConnectPeerId();
                  }
                }}
              />
              <button
                type="button"
                className="kr-btn primary"
                disabled={connecting || privateBusy || !peerIdInput.trim()}
                onClick={onConnectPeerId}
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
                </div>
              </details>
            )}
          </div>
        )}

        {/* ================= TAB 2: LAN SCAN & MANUAL IP:PORT ================= */}
        {tab === "lan" && (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                IP:Port
              </span>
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
