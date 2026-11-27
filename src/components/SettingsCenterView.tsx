import type {
  AccountSessionView,
  AgentHostStatusView,
  BuildFlavorInfo,
  DesktopPermissionStatus,
  EntitlementPolicy,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  SelfHostedRelayNode,
} from "../types/remote";

interface SettingsCenterViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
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
  onOpenAuthModal: (mode: "login" | "register" | "private") => void;
  onOpenAccountManage: () => void;
  onSignOut: () => void;
  onEmergencyStopAgent: () => void;
  onResumeAgentHost: () => void;
  onRequestCapturePerm: () => void;
  onOpenA11yWizard: () => void;
  onSaveAgentPin: (pin: string | null) => void;
  onRemoveSelfHostedRelay: (id: string) => void;
  onOpenAddModal: () => void;
}

export function SettingsCenterView(props: SettingsCenterViewProps) {
  const {
    t,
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
    onOpenAuthModal,
    onOpenAccountManage,
    onSignOut,
    onEmergencyStopAgent,
    onResumeAgentHost,
    onRequestCapturePerm,
    onOpenA11yWizard,
    onSaveAgentPin,
    onRemoveSelfHostedRelay,
    onOpenAddModal,
  } = props;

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
            <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 2 }}>
              {account.cloud_url && (
                <button className="kr-btn" style={{ flex: 1 }} onClick={onOpenAccountManage}>
                  {t("app.accountManageBtn")}
                </button>
              )}
              <button className="kr-btn danger" style={{ flex: 1 }} onClick={onSignOut}>
                {t("app.signOutBtn")}
              </button>
            </div>
          </>
        ) : (
          <>
            <div style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
              {t("hosts.signInPromptDesc")}
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button className="kr-btn primary" style={{ flex: 1 }} onClick={() => onOpenAuthModal("login")}>
                {t("app.modeLogin")}
              </button>
              <button className="kr-btn" style={{ flex: 1 }} onClick={() => onOpenAuthModal("register")}>
                {t("app.modeRegister")}
              </button>
            </div>
          </>
        )}
      </div>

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
                style={{
                  flex: 1,
                  borderColor: screenGranted ? "rgba(34, 197, 94, 0.45)" : undefined,
                  color: screenGranted ? "var(--online-text)" : undefined,
                }}
                onClick={onRequestCapturePerm}
              >
                {`${screenPermLabel} · ${t(
                  screenGranted ? "agentShield.permGrantedTag" : "agentShield.permMissingTag"
                )}`}
              </button>
              <button
                className="kr-btn"
                style={{
                  flex: 1,
                  borderColor: inputGranted ? "rgba(34, 197, 94, 0.45)" : undefined,
                  color: inputGranted ? "var(--online-text)" : undefined,
                }}
                onClick={onOpenA11yWizard}
              >
                {`${inputPermLabel} · ${t(
                  inputGranted ? "agentShield.permGrantedTag" : "agentShield.permMissingTag"
                )}`}
              </button>
            </div>
            <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
              <input
                className="kr-input"
                type="password"
                style={{ flex: 1, minWidth: 0 }}
                value={agentPinDraft}
                onChange={(e) => setAgentPinDraft(e.target.value)}
                placeholder={t("agentShield.pinSectionLabel")}
              />
              <button
                className="kr-btn"
                disabled={agentPinDraft.trim().length < 4}
                onClick={() => onSaveAgentPin(agentPinDraft.trim())}
              >
                {t("agentShield.pinSetBtn")}
              </button>
              {agentHostStatus.requires_pin && (
                <button className="kr-btn" onClick={() => onSaveAgentPin(null)}>
                  {t("agentShield.pinClearBtn")}
                </button>
              )}
            </div>
          </div>
        );
      })()}

      {/* Appearance & Language */}
      <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        <div style={{ fontSize: 14, fontWeight: 700 }}>{t("mobile.mePrefsSection")}</div>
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
