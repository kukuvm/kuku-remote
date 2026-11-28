import { useEffect, useState } from "react";
import type {
  AccountSessionView,
  AgentHostStatusView,
  BuildFlavorInfo,
  ConnectedHostView,
  DesktopPermissionStatus,
  EntitlementPolicy,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  SelfHostedRelayNode,
} from "../types/remote";
import type { AppLockConfig } from "./MobileAppLockOverlay";

interface SettingsCenterViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  account: AccountSessionView | null;
  policy: EntitlementPolicy | undefined;
  flavorInfo: BuildFlavorInfo | null;
  privateCloud: PrivateCloudStatusView | null;
  privateNodeInput: string;
  setPrivateNodeInput: (val: string) => void;
  privateKeyInput: string;
  setPrivateKeyInput: (val: string) => void;
  privateBusy: boolean;
  onSavePrivateCloud: () => void;
  onClearPrivateCloud: () => void;
  agentHostStatus: AgentHostStatusView | null;
  desktopPermissions?: DesktopPermissionStatus | null;
  cloudNodes?: MeshNodeSummary[];
  hosts?: ConnectedHostView[];
  onSaveDeviceName?: (deviceName: string | null) => void;
  onRefreshMyDevices?: () => void;
  onRemoteSignOutDevice?: (deviceId: string, lanAddrs: string[], displayName: string) => void;
  agentPinDraft: string;
  setAgentPinDraft: (val: string) => void;
  language: string;
  setLanguage: (code: string) => void;
  locales: Array<{ code: string; nativeName: string }>;
  theme: "dark" | "light";
  setTheme: (next: "dark" | "light") => void;
  officialNodes: OfficialRelayNodeCert[];
  selectedOfficialNodeId: string;
  setSelectedOfficialNodeId: (val: string) => void;
  selfHostedNodes: SelfHostedRelayNode[];
  selectedSelfHostedId: string;
  setSelectedSelfHostedId: (val: string) => void;
  appLockConfig: AppLockConfig;
  onOpenAppLockSetup: () => void;
  onLockNow: () => void;
  onOpenQrScanner: () => void;
  onOpenAuthModal: (mode: "qr" | "login" | "register" | "private") => void;
  onOpenAccountManage: () => void;
  onSignOut: () => void;
  onEmergencyStopAgent: () => void;
  onDisconnectActiveAgent?: () => void;
  onResumeAgentHost: () => void;
  onUpdateHostPreferences?: (opts: {
    rememberHostingState?: boolean;
    launchAtLogin?: boolean;
    closeToTray?: boolean;
    silentAutostart?: boolean;
  }) => void;
  onOpenMobileAutostartWizard?: () => void;
  onRequestCapturePerm: () => void;
  onOpenA11yWizard: () => void;
  onOpenRestrictedSettings: () => void;
  onSaveAgentPin: (pin: string | null) => void;
  onUpdateSecurityOptions: (opts: {
    dynamicTokenEnabled?: boolean;
    manualApprovalEnabled?: boolean;
    requireVerifyForSameAccount?: boolean;
  }) => void;
  onRotateDynamicToken: () => void;
  onCopyDynamicToken: (token: string) => void;
  onRefreshAgentStatus: () => void;
  onRemoveSelfHostedRelay: (id: string) => void;
  onOpenAddModal: () => void;
}

function formatTokenCountdown(expiresAtMs?: number): string {
  if (!expiresAtMs) return "05:00";
  const sec = Math.max(0, Math.ceil((expiresAtMs - Date.now()) / 1000));
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

function formatDynamicTokenDisplay(raw: string): string {
  const clean = raw.trim();
  if (clean.length === 8) {
    return `${clean.slice(0, 4)}-${clean.slice(4)}`;
  }
  return clean;
}

export function SettingsCenterView(props: SettingsCenterViewProps) {
  const {
    t,
    isMobile,
    account,
    flavorInfo,
    privateCloud,
    privateNodeInput,
    setPrivateNodeInput,
    privateKeyInput,
    setPrivateKeyInput,
    privateBusy,
    onSavePrivateCloud,
    onClearPrivateCloud,
    agentHostStatus,
    desktopPermissions,
    cloudNodes = [],
    hosts = [],
    onSaveDeviceName,
    onRefreshMyDevices,
    onRemoteSignOutDevice,
    agentPinDraft,
    setAgentPinDraft,
    language,
    setLanguage,
    locales,
    theme,
    setTheme,
    officialNodes,
    selectedOfficialNodeId,
    setSelectedOfficialNodeId,
    selfHostedNodes,
    selectedSelfHostedId,
    setSelectedSelfHostedId,
    appLockConfig,
    onOpenAppLockSetup,
    onLockNow,
    onOpenQrScanner,
    onOpenAuthModal,
    onOpenAccountManage,
    onSignOut,
    onEmergencyStopAgent,
    onDisconnectActiveAgent,
    onResumeAgentHost,
    onUpdateHostPreferences,
    onOpenMobileAutostartWizard,
    onRequestCapturePerm,
    onOpenA11yWizard,
    onOpenRestrictedSettings,
    onSaveAgentPin,
    onUpdateSecurityOptions,
    onRotateDynamicToken,
    onCopyDynamicToken,
    onRefreshAgentStatus,
    onRemoveSelfHostedRelay,
    onOpenAddModal,
  } = props;

  const selfDeviceId =
    agentHostStatus?.host_id || account?.device_id || privateCloud?.device_id || "";
  const [deviceNameDraft, setDeviceNameDraft] = useState<string>(
    agentHostStatus?.host_name ?? ""
  );
  const [confirmSignOutDeviceId, setConfirmSignOutDeviceId] = useState<string | null>(null);

  useEffect(() => {
    if (agentHostStatus?.host_name) {
      setDeviceNameDraft((prev) => (prev ? prev : agentHostStatus.host_name!));
    }
  }, [agentHostStatus?.host_name]);

  const [tokenCountdown, setTokenCountdown] = useState(() =>
    formatTokenCountdown(agentHostStatus?.dynamic_token_expires_at_ms)
  );

  useEffect(() => {
    if (!agentHostStatus?.dynamic_token_enabled || !agentHostStatus?.dynamic_token_expires_at_ms) {
      return;
    }
    const exp = agentHostStatus.dynamic_token_expires_at_ms;
    setTokenCountdown(formatTokenCountdown(exp));
    let refreshed = false;
    const timer = window.setInterval(() => {
      const remSec = Math.max(0, Math.ceil((exp - Date.now()) / 1000));
      setTokenCountdown(formatTokenCountdown(exp));
      if (remSec <= 0 && !refreshed) {
        refreshed = true;
        onRefreshAgentStatus();
      }
    }, 1000);
    return () => window.clearInterval(timer);
  }, [
    agentHostStatus?.dynamic_token_enabled,
    agentHostStatus?.dynamic_token_expires_at_ms,
    agentHostStatus?.dynamic_token,
    onRefreshAgentStatus,
  ]);

  return (
    <div
      className="kr-scroll"
      style={{
        flex: 1,
        padding: "16px 20px",
        display: "grid",
        gridTemplateColumns: "repeat(auto-fit, minmax(300px, 1fr))",
        gap: 14,
        alignContent: "start",
      }}
    >
      {/* Account */}
      <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={{ fontSize: 14, fontWeight: 700 }}>{t("mobile.meAccountSection")}</span>
          <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            v{flavorInfo?.app_version ?? "0.1.0.0000"}
          </span>
        </div>
        {account?.signed_in ? (
          <>
            <div style={{ fontSize: 14, fontWeight: 600 }}>{account.display_name ?? account.email}</div>
            {account.email && <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{account.email}</div>}
            {account.cloud_url && (
              <div
                style={{
                  fontSize: 12,
                  display: "flex",
                  alignItems: "center",
                  gap: 6,
                  color: account.cloud_online ? "var(--online-text)" : account.cloud_error ? "var(--danger-text)" : "var(--text-secondary)",
                }}
              >
                <span
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: 999,
                    background: account.cloud_online ? "var(--online)" : account.cloud_error ? "var(--danger)" : "#f59e0b",
                  }}
                />
                <span>
                  {account.cloud_online
                    ? t("app.cloudSignalOnline")
                    : account.cloud_error
                      ? t("app.cloudSignalError", { error: account.cloud_error })
                      : t("app.cloudSignalConnecting")}
                </span>
              </div>
            )}
            {!isMobile && (
              <div
                style={{
                  fontSize: 11.5,
                  padding: "7px 10px",
                  borderRadius: 8,
                  background:
                    account.trust_mode === "temporary"
                      ? "rgba(245, 158, 11, 0.12)"
                      : "var(--bg-elevated)",
                  border: `1px solid ${
                    account.trust_mode === "temporary"
                      ? "rgba(245, 158, 11, 0.4)"
                      : "var(--border-subtle)"
                  }`,
                  color: "var(--text-secondary)",
                  lineHeight: 1.45,
                }}
              >
                {account.trust_mode === "temporary"
                  ? t("kuku.trustBadgeTemp", { mins: account.temp_idle_timeout_mins ?? 30 })
                  : t("kuku.trustBadgeTrusted")}
              </div>
            )}
            {isMobile ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 8, marginTop: 2 }}>
                <button className="kr-btn primary" onClick={onOpenQrScanner}>
                  {t("kuku.qrScanDesktopBtn")}
                </button>
                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                  {account.cloud_url && (
                    <button className="kr-btn" style={{ flex: 1 }} onClick={onOpenAccountManage}>
                      {t("app.accountManageBtn")}
                    </button>
                  )}
                  <button className="kr-btn danger" style={{ flex: 1 }} onClick={onSignOut}>
                    {t("app.signOutBtn")}
                  </button>
                </div>
              </div>
            ) : (
              <>
                {account.cloud_url && (
                  <button className="kr-btn" onClick={onOpenAccountManage}>
                    {t("app.accountManageBtn")}
                  </button>
                )}
                <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.45 }}>
                  {t("kuku.desktopNoSignOutHint")}
                </div>
              </>
            )}
          </>
        ) : (
          <>
            <div style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
              {t("hosts.signInPromptDesc")}
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              {isMobile ? (
                <>
                  <button className="kr-btn primary" style={{ flex: 1 }} onClick={() => onOpenAuthModal("login")}>
                    {t("app.modeLogin")}
                  </button>
                  <button className="kr-btn" style={{ flex: 1 }} onClick={() => onOpenAuthModal("register")}>
                    {t("app.modeRegister")}
                  </button>
                </>
              ) : (
                <>
                  <button className="kr-btn primary" style={{ flex: 1 }} onClick={() => onOpenAuthModal("qr")}>
                    {t("kuku.modeQrTab")}
                  </button>
                  <button className="kr-btn" style={{ flex: 1 }} onClick={() => onOpenAuthModal("login")}>
                    {t("app.modeLogin")}
                  </button>
                </>
              )}
            </div>
          </>
        )}
      </div>

      {/* My Devices (Account Device Management & Anti-Mistouch Remote Sign-Out) */}
      {account?.signed_in && (() => {
        const otherDevices = cloudNodes.filter(
          (n) => !selfDeviceId || n.device_id !== selfDeviceId
        );
        const selfMeshEntry = cloudNodes.find(
          (n) => Boolean(selfDeviceId) && n.device_id === selfDeviceId
        );
        const selfName =
          agentHostStatus?.host_name ||
          selfMeshEntry?.display_name ||
          account.display_name ||
          flavorInfo?.os_platform ||
          "KuKu Device";

        return (
          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 14, fontWeight: 700 }}>{t("kuku.myDevicesCardTitle")}</span>
              {onRefreshMyDevices && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
                  onClick={onRefreshMyDevices}
                >
                  {t("kuku.myDevicesRefreshBtn")}
                </button>
              )}
            </div>
            <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
              {t("kuku.myDevicesSubtitle")}
            </div>

            <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
              {/* Current Device Row */}
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--accent-border)",
                }}
              >
                <div style={{ minWidth: 0 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <span style={{ fontSize: 13, fontWeight: 700, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {selfName}
                    </span>
                    <span className="kr-status-pill online" style={{ padding: "0 6px", fontSize: 10.5 }}>
                      {t("kuku.myDevicesSelfTag")}
                    </span>
                  </div>
                  <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2 }}>
                    {flavorInfo?.os_platform ?? "local"}
                  </div>
                </div>
                {isMobile && (
                  <button
                    type="button"
                    className="kr-btn danger"
                    style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5, flexShrink: 0 }}
                    onClick={onSignOut}
                  >
                    {t("app.signOutBtn")}
                  </button>
                )}
              </div>

              {/* Other Devices Bound to Current Account */}
              {otherDevices.map((dev) => {
                const isConfirming = confirmSignOutDeviceId === dev.device_id;
                const liveConn = hosts.find((h) => h.host_id === dev.device_id && h.connected);
                const isOnline = Boolean(dev.online || liveConn);
                const addrs =
                  dev.lan_addrs && dev.lan_addrs.length > 0
                    ? dev.lan_addrs
                    : liveConn
                    ? [liveConn.addr]
                    : [];

                return (
                  <div
                    key={dev.device_id}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      padding: "8px 10px",
                      borderRadius: 9,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                    }}
                  >
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <span style={{ fontSize: 13, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {dev.display_name}
                        </span>
                        <span className={`kr-status-pill ${isOnline ? "online" : "offline"}`} style={{ padding: "0 6px", fontSize: 10.5 }}>
                          {isOnline ? t("hosts.onlineLabel") : t("hosts.nodeOffline")}
                        </span>
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2 }}>
                        {dev.os_platform}
                      </div>
                    </div>

                    {isMobile && onRemoteSignOutDevice ? (
                      isConfirming ? (
                        <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
                          <button
                            type="button"
                            className="kr-btn danger"
                            style={{ height: 28, minHeight: 28, padding: "0 8px", fontSize: 11.5 }}
                            onClick={() => {
                              setConfirmSignOutDeviceId(null);
                              onRemoteSignOutDevice(dev.device_id, addrs, dev.display_name);
                            }}
                          >
                            {t("kuku.myDevicesConfirmSignOutBtn")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            style={{ height: 28, minHeight: 28, padding: "0 8px", fontSize: 11.5 }}
                            onClick={() => setConfirmSignOutDeviceId(null)}
                          >
                            {t("app.cancel")}
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          className="kr-btn danger"
                          style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5, flexShrink: 0 }}
                          onClick={() => setConfirmSignOutDeviceId(dev.device_id)}
                        >
                          {t("kuku.myDevicesSignOutBtn")}
                        </button>
                      )
                    ) : null}
                  </div>
                );
              })}

              {otherDevices.length === 0 && (
                <div style={{ fontSize: 11.5, color: "var(--text-muted)", padding: "2px 2px" }}>
                  {t("kuku.myDevicesEmptyHint")}
                </div>
              )}
            </div>
          </div>
        );
      })()}

      {/* Mobile App Security Lock (PIN / Gesture + Biometric) */}
      {isMobile && (
        <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <span style={{ fontSize: 14, fontWeight: 700 }}>{t("kuku.appLockCardTitle")}</span>
            {appLockConfig.enabled && (
              <span className="kr-status-pill online">ON</span>
            )}
          </div>
          <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
            {!appLockConfig.enabled
              ? t("kuku.appLockStatusOff")
              : `${
                  appLockConfig.mode === "gesture"
                    ? t("kuku.appLockStatusGesture")
                    : t("kuku.appLockStatusPin")
                }${appLockConfig.biometricEnabled ? t("kuku.appLockBioSuffix") : ""}`}
          </div>
          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className={`kr-btn ${appLockConfig.enabled ? "" : "primary"}`}
              style={{ flex: 1 }}
              onClick={onOpenAppLockSetup}
            >
              {appLockConfig.enabled ? t("kuku.appLockManageBtn") : t("kuku.appLockSetupBtn")}
            </button>
            {appLockConfig.enabled && (
              <button type="button" className="kr-btn" style={{ flex: 1 }} onClick={onLockNow}>
                {t("kuku.appLockNowBtn")}
              </button>
            )}
          </div>
        </div>
      )}

      {/* RustDesk-Style Zero-Login Private Cloud Card */}
      <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={{ fontSize: 14, fontWeight: 700 }}>{t("hosts.privateCloudTitle")}</span>
          {privateCloud?.peer_code && (
            <span
              style={{
                fontSize: 11.5,
                fontFamily: "ui-monospace, SFMono-Regular, monospace",
                color: "var(--text-secondary)",
              }}
            >
              ID {privateCloud.peer_code.replace(/(\d{3})(?=\d)/g, "$1 ")}
            </span>
          )}
        </div>
        {privateCloud?.enabled ? (
          <>
            <div style={{ fontSize: 12, display: "flex", alignItems: "center", gap: 6, color: "var(--online-text)" }}>
              <span style={{ width: 7, height: 7, borderRadius: 999, background: "var(--online)" }} />
              <span>{t("hosts.privateCloudOnline")}</span>
            </div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", wordBreak: "break-all" }}>
              {privateCloud.ws_url}
            </div>
            <button
              className="kr-btn danger"
              disabled={privateBusy}
              onClick={onClearPrivateCloud}
            >
              {t("hosts.privateCloudDisableBtn")}
            </button>
          </>
        ) : (
          <>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
              {t("hosts.privateCloudDesc")}
            </div>
            <input
              className="kr-input"
              value={privateNodeInput}
              onChange={(e) => setPrivateNodeInput(e.target.value)}
              placeholder={t("hosts.privateNodePlaceholder")}
            />
            <input
              className="kr-input"
              type="password"
              value={privateKeyInput}
              onChange={(e) => setPrivateKeyInput(e.target.value)}
              placeholder={t("hosts.privateKeyPlaceholder")}
            />
            <button
              className="kr-btn primary"
              disabled={privateBusy || !privateNodeInput.trim()}
              onClick={onSavePrivateCloud}
            >
              {privateBusy ? t("hosts.connectingBtn") : t("hosts.privateCloudSaveBtn")}
            </button>
          </>
        )}
      </div>

      {/* Local Host / Agent Safety Center (OFF by default; requires OS permissions before enabling) */}
      {agentHostStatus?.supported && (() => {
        const isDesktopPerms = Boolean(desktopPermissions?.supported);
        const screenGranted = isDesktopPerms
          ? Boolean(desktopPermissions?.screen_capture_granted || agentHostStatus.screen_capture_granted)
          : Boolean(agentHostStatus.screen_capture_granted);
        const inputGranted = isDesktopPerms
          ? Boolean(desktopPermissions?.input_control_granted || agentHostStatus.input_control_granted)
          : Boolean(agentHostStatus.input_control_granted);
        const screenPermLabel = isDesktopPerms
          ? t("agentShield.desktopScreenPermBtn")
          : t("agentShield.capturePermBtn");
        const inputPermLabel = isDesktopPerms
          ? t("agentShield.desktopInputPermBtn")
          : t("agentShield.a11yPermBtn");
        const missingPerms: string[] = [];
        if (!screenGranted) missingPerms.push(screenPermLabel);
        if (!inputGranted) missingPerms.push(inputPermLabel);
        const permissionsReady = missingPerms.length === 0;
        const missingSeparator = language.startsWith("zh") ? "、" : ", ";

        return (
          <div
            className="kr-card"
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 9,
              borderColor: agentHostStatus.listening ? "rgba(239, 68, 68, 0.4)" : "var(--border-subtle)",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 14, fontWeight: 700 }}>{t("mobile.meShieldSection")}</span>
              {agentHostStatus.blackout_enabled && (
                <span className="kr-status-pill online">{t("agentShield.blackoutActive")}</span>
              )}
            </div>
            <div style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
              {agentHostStatus.listening
                ? t("agentShield.listeningBadge", { port: agentHostStatus.krp_port })
                : t("agentShield.pausedBadge")}
            </div>
            <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.45 }}>
              {agentHostStatus.bound_account_user_id
                ? t("agentShield.boundAccountLine", { id: agentHostStatus.bound_account_user_id })
                : t("agentShield.unboundWarning")}
            </div>

            {/* Custom Controlled Host Device Name */}
            {onSaveDeviceName && (
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: 5,
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                }}
              >
                <div style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
                  {t("kuku.deviceNameLabel")}
                </div>
                <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
                  <input
                    className="kr-input"
                    style={{ flex: 1, minWidth: 0 }}
                    value={deviceNameDraft}
                    onChange={(e) => setDeviceNameDraft(e.target.value)}
                    placeholder={agentHostStatus.host_name || t("kuku.deviceNamePlaceholder")}
                  />
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ flexShrink: 0 }}
                    onClick={() => onSaveDeviceName(deviceNameDraft.trim() || null)}
                  >
                    {t("kuku.deviceNameSaveBtn")}
                  </button>
                </div>
              </div>
            )}
            {!agentHostStatus.listening && !permissionsReady && (
              <div style={{ fontSize: 11.5, color: "#d97706", lineHeight: 1.45 }}>
                {t("agentShield.permGateHint", { missing: missingPerms.join(missingSeparator) })}
              </div>
            )}
            {agentHostStatus.listening ? (
              <button className="kr-btn danger" onClick={onEmergencyStopAgent}>
                {t("agentShield.emergencyStopBtn")}
              </button>
            ) : (
              <button
                className="kr-btn primary"
                disabled={!permissionsReady}
                onClick={onResumeAgentHost}
              >
                {t("agentShield.resumeHostBtn")}
              </button>
            )}
            <div style={{ display: "flex", gap: 8 }}>
              <button
                className="kr-btn"
                disabled={screenGranted}
                style={{
                  flex: 1,
                  borderColor: screenGranted ? "var(--online-border)" : undefined,
                  color: screenGranted ? "var(--online-text)" : undefined,
                  opacity: screenGranted ? 0.92 : undefined,
                  cursor: screenGranted ? "default" : "pointer",
                }}
                onClick={() => {
                  if (!screenGranted) onRequestCapturePerm();
                }}
              >
                {`${screenPermLabel} · ${t(
                  screenGranted ? "agentShield.permGrantedTag" : "agentShield.permMissingTag"
                )}`}
              </button>
              <button
                className="kr-btn"
                disabled={inputGranted}
                style={{
                  flex: 1,
                  borderColor: inputGranted ? "var(--online-border)" : undefined,
                  color: inputGranted ? "var(--online-text)" : undefined,
                  opacity: inputGranted ? 0.92 : undefined,
                  cursor: inputGranted ? "default" : "pointer",
                }}
                onClick={() => {
                  if (!inputGranted) onOpenA11yWizard();
                }}
              >
                {`${inputPermLabel} · ${t(
                  inputGranted ? "agentShield.permGrantedTag" : "agentShield.permMissingTag"
                )}`}
              </button>
            </div>

            {!isDesktopPerms && !inputGranted && (
              <div
                style={{
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "rgba(245, 158, 11, 0.11)",
                  border: "1px solid rgba(245, 158, 11, 0.35)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                  {t("kuku.restrictedSettingsHint")}
                </div>
                <button type="button" className="kr-btn" onClick={onOpenRestrictedSettings}>
                  {t("kuku.restrictedSettingsBtn")}
                </button>
              </div>
            )}

            {agentHostStatus.self_hosted_security_enforced && (
              <div
                style={{
                  padding: "8px 10px",
                  borderRadius: 9,
                  background: "rgba(16, 185, 129, 0.12)",
                  border: "1px solid rgba(16, 185, 129, 0.42)",
                  fontSize: 11.5,
                  color: "var(--online-text)",
                  lineHeight: 1.45,
                }}
              >
                {t("kuku.selfHostedEnforcedBanner")}
              </div>
            )}

            {/* 1. Unified Static Security Code */}
            <div style={{ display: "flex", gap: 6, alignItems: "center", marginTop: 2 }}>
              <input
                className="kr-input"
                type="password"
                style={{ flex: 1, minWidth: 0 }}
                value={agentPinDraft}
                onChange={(e) => setAgentPinDraft(e.target.value)}
                placeholder={
                  agentHostStatus.has_static_pin
                    ? t("agentShield.pinSetPlaceholderActive")
                    : t("agentShield.pinSectionLabel")
                }
              />
              <button
                className="kr-btn"
                disabled={agentPinDraft.trim().length < 4}
                onClick={() => onSaveAgentPin(agentPinDraft.trim())}
              >
                {t("agentShield.pinSetBtn")}
              </button>
              {agentHostStatus.has_static_pin && (
                <button className="kr-btn" onClick={() => onSaveAgentPin(null)}>
                  {t("agentShield.pinClearBtn")}
                </button>
              )}
            </div>

            {/* 2. 5-Minute Auto-Rotating Dynamic Security Token */}
            <div
              style={{
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 9,
                display: "flex",
                flexDirection: "column",
                gap: 7,
              }}
            >
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  cursor: "pointer",
                }}
              >
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 12.5, fontWeight: 600 }}>{t("kuku.secDynamicTokenTitle")}</div>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                    {t("kuku.secDynamicTokenDesc")}
                  </div>
                </div>
                <input
                  type="checkbox"
                  checked={Boolean(agentHostStatus.dynamic_token_enabled)}
                  disabled={Boolean(
                    agentHostStatus.self_hosted_security_enforced &&
                      !agentHostStatus.has_static_pin &&
                      !agentHostStatus.manual_approval_enabled
                  )}
                  onChange={(e) =>
                    onUpdateSecurityOptions({ dynamicTokenEnabled: e.target.checked })
                  }
                />
              </label>

              {agentHostStatus.dynamic_token_enabled && agentHostStatus.dynamic_token && (
                <div
                  style={{
                    padding: "8px 10px",
                    borderRadius: 9,
                    background: "var(--bg-elevated)",
                    border: "1px solid var(--accent-border)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                  }}
                >
                  <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                    <span
                      style={{
                        fontSize: 15,
                        fontWeight: 700,
                        letterSpacing: "0.08em",
                        fontFamily: "ui-monospace, SFMono-Regular, monospace",
                        color: "var(--accent-text)",
                      }}
                    >
                      {formatDynamicTokenDisplay(agentHostStatus.dynamic_token)}
                    </span>
                    <span style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                      {t("kuku.secDynamicTokenTtl", { time: tokenCountdown })}
                    </span>
                  </div>
                  <div style={{ display: "flex", gap: 6 }}>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                      onClick={() => onCopyDynamicToken(agentHostStatus.dynamic_token!)}
                    >
                      {t("kuku.secDynamicTokenCopy")}
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                      onClick={onRotateDynamicToken}
                    >
                      {t("kuku.secDynamicTokenRotate")}
                    </button>
                  </div>
                </div>
              )}
            </div>

            {/* 3. Manual Approval for Incoming Control Requests */}
            <label
              style={{
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 8,
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                cursor: "pointer",
              }}
            >
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 12.5, fontWeight: 600 }}>{t("kuku.secManualApprovalTitle")}</div>
                <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                  {t("kuku.secManualApprovalDesc")}
                </div>
              </div>
              <input
                type="checkbox"
                checked={Boolean(agentHostStatus.manual_approval_enabled)}
                onChange={(e) =>
                  onUpdateSecurityOptions({ manualApprovalEnabled: e.target.checked })
                }
              />
            </label>

            {/* 4. Require Security Verification Even for Same Account (optional on Official, mandatory on Self-Hosted) */}
            <label
              style={{
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 8,
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                cursor: agentHostStatus.self_hosted_security_enforced ? "default" : "pointer",
              }}
            >
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                  {t("kuku.secSameAccountVerifyTitle")}
                </div>
                <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                  {t("kuku.secSameAccountVerifyDesc")}
                </div>
              </div>
              <input
                type="checkbox"
                checked={Boolean(
                  agentHostStatus.self_hosted_security_enforced ||
                    agentHostStatus.require_verify_for_same_account
                )}
                disabled={Boolean(agentHostStatus.self_hosted_security_enforced)}
                onChange={(e) =>
                  onUpdateSecurityOptions({ requireVerifyForSameAccount: e.target.checked })
                }
              />
            </label>

            {/* 5. Background Resident, Host State Memory & Launch at Login */}
            <div
              style={{
                borderTop: "1px solid var(--border-subtle)",
                paddingTop: 9,
                display: "flex",
                flexDirection: "column",
                gap: 8,
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 700, color: "var(--text-secondary)" }}>
                {t("kuku.hostPersistenceSection")}
              </div>

              {(agentHostStatus.active_controllers?.length ?? 0) > 0 && onDisconnectActiveAgent && (
                <div
                  style={{
                    padding: "8px 10px",
                    borderRadius: 9,
                    background: "rgba(16, 185, 129, 0.12)",
                    border: "1px solid rgba(16, 185, 129, 0.42)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                  }}
                >
                  <span style={{ fontSize: 11.5, color: "var(--online-text)", fontWeight: 600 }}>
                    {t("kuku.guardTitleMulti", {
                      count: agentHostStatus.active_controllers!.length,
                      name: agentHostStatus.active_controllers![0].client_name,
                    })}
                  </span>
                  <button
                    type="button"
                    className="kr-btn danger"
                    style={{ height: 26, minHeight: 26, padding: "0 9px", fontSize: 11 }}
                    onClick={onDisconnectActiveAgent}
                  >
                    {t("kuku.guardDisconnectBtn")}
                  </button>
                </div>
              )}

              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  cursor: "pointer",
                }}
              >
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                    {t("kuku.rememberHostStateTitle")}
                  </div>
                  <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                    {t("kuku.rememberHostStateDesc")}
                  </div>
                </div>
                <input
                  type="checkbox"
                  checked={agentHostStatus.remember_hosting_state ?? true}
                  onChange={(e) =>
                    onUpdateHostPreferences?.({ rememberHostingState: e.target.checked })
                  }
                />
              </label>

              {!isMobile ? (
                <>
                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("kuku.launchAtLoginTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("kuku.launchAtLoginDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={Boolean(agentHostStatus.launch_at_login)}
                      onChange={(e) =>
                        onUpdateHostPreferences?.({ launchAtLogin: e.target.checked })
                      }
                    />
                  </label>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("kuku.closeToTrayTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("kuku.closeToTrayDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={agentHostStatus.close_to_tray ?? true}
                      onChange={(e) =>
                        onUpdateHostPreferences?.({ closeToTray: e.target.checked })
                      }
                    />
                  </label>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("kuku.silentAutostartTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("kuku.silentAutostartDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={agentHostStatus.silent_autostart ?? true}
                      onChange={(e) =>
                        onUpdateHostPreferences?.({ silentAutostart: e.target.checked })
                      }
                    />
                  </label>
                </>
              ) : (
                !isDesktopPerms &&
                onOpenMobileAutostartWizard && (
                  <button
                    type="button"
                    className="kr-btn"
                    onClick={onOpenMobileAutostartWizard}
                  >
                    {t("kuku.mobileAutostartBtn")}
                  </button>
                )
              )}
            </div>
          </div>
        );
      })()}

      {/* Appearance & Language */}
      <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ fontSize: 14, fontWeight: 700 }}>{t("mobile.mePrefsSection")}</div>
        {!agentHostStatus?.supported && onSaveDeviceName && (
          <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
            <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
              {t("kuku.deviceNameLabel")}
            </span>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="kr-input"
                style={{ flex: 1, minWidth: 0 }}
                value={deviceNameDraft}
                onChange={(e) => setDeviceNameDraft(e.target.value)}
                placeholder={t("kuku.deviceNamePlaceholder")}
              />
              <button
                type="button"
                className="kr-btn primary"
                onClick={() => onSaveDeviceName(deviceNameDraft.trim() || null)}
              >
                {t("kuku.deviceNameSaveBtn")}
              </button>
            </div>
          </div>
        )}
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <span style={{ fontSize: 13, color: "var(--text-secondary)" }}>{t("mobile.meLanguageLabel")}</span>
          <select
            className="kr-input"
            value={language}
            onChange={(e) => setLanguage(e.target.value)}
            style={{ width: 170 }}
          >
            {locales.map((loc) => (
              <option key={loc.code} value={loc.code}>
                {loc.nativeName}
              </option>
            ))}
          </select>
        </div>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
          <span style={{ fontSize: 13, color: "var(--text-secondary)" }}>{t("mobile.meThemeLabel")}</span>
          <button
            className="kr-btn"
            style={{ minWidth: 110 }}
            onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
          >
            {theme === "dark" ? t("app.themeLight") : t("app.themeDark")}
          </button>
        </div>
      </div>

      {/* Relay Routing */}
      <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={{ fontSize: 14, fontWeight: 700 }}>{t("mobile.meRelaySection")}</span>
          <button className="kr-btn" onClick={onOpenAddModal}>
            + {t("hosts.addSelfHostedBtn")}
          </button>
        </div>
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
              {sh.name}
            </option>
          ))}
        </select>
        {selfHostedNodes.map((sh) => (
          <div
            key={sh.id}
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 6,
              fontSize: 12,
              color: "var(--text-secondary)",
            }}
          >
            <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
              {sh.name}
            </span>
            <button className="kr-btn danger" style={{ height: 24, padding: "0 8px" }} onClick={() => onRemoveSelfHostedRelay(sh.id)}>
              ×
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}
