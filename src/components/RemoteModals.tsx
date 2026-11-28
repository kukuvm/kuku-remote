import type {
  AccountSessionView,
  ConnectedHostView,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  RemoteTargetSummary,
  SelfHostedRelayNode,
} from "../types/remote";

interface AddDeviceModalProps {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  account: AccountSessionView | null;
  privateCloud: PrivateCloudStatusView | null;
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
  if (!props.open) return null;
  const {
    onClose,
    t,
    isMobile,
    account,
    privateCloud,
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

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 430,
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 12,
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ fontSize: 15.5, fontWeight: 700 }}>{t("mobile.addDeviceModalTitle")}</div>
          <button type="button" className="kr-btn" onClick={onClose}>
            {t("app.cancel")}
          </button>
        </div>

        {/* Mobile Quick Entry: Scan Desktop QR Code to Sign In PC */}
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

        {/* Cloud Account Auto-Sync or Zero-Login Private Cloud */}
        {privateCloud?.enabled ? (
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-secondary)" }}>
                {t("hosts.connectByPeerIdTitle")}
              </span>
              <span style={{ fontSize: 11, color: "var(--online-text)" }}>
                {t("hosts.privateCloudOnline")}
              </span>
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="kr-input"
                value={peerIdInput}
                onChange={(e) => setPeerIdInput(e.target.value)}
                placeholder={t("hosts.peerIdPlaceholder")}
              />
              <button
                type="button"
                className="kr-btn primary"
                disabled={connecting || !peerIdInput.trim()}
                onClick={onConnectPeerId}
              >
                {connecting ? t("hosts.connectingBtn") : t("hosts.connectBtn")}
              </button>
            </div>
          </div>
        ) : (
          !account?.signed_in && (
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
                <button
                  type="button"
                  className="kr-btn"
                  style={{ flex: "1 1 100%" }}
                  onClick={() => {
                    onClose();
                    onOpenAuthModal("private");
                  }}
                >
                  {t("app.modePrivate")}
                </button>
              </div>
            </div>
          )
        )}

        {/* LAN Scan + Direct IP:Port */}
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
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
        </div>

        {/* Self-Hosted Relay Room */}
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
  const runningNames = prompt.runningOthers.map((tg) => tg.name).join("、");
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
