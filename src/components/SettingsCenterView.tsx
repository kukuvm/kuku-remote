import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  copyTextSafe,
  isIosClient,
  isWebControllerRuntime,
  remoteApi,
  triggerHapticSafe,
} from "../api/remote";
import { MoonIcon, ScanConnectIcon, SunIcon } from "./Icons";
import { resolveEffectiveAvatar, UserAvatar } from "./UserAvatar";
import { ThemePaletteControls } from "../theme/ThemePalettePopover";
import { resolveIncomingControllerTransport } from "../utils/lanTransport";
import type { ThemePreferencesV2 } from "../theme/themeEngine";
import type {
  AccountSessionView,
  AgentHostStatusView,
  BuildFlavorInfo,
  ConnectedHostView,
  DesktopPermissionStatus,
  DynamicNetworkProfile,
  EntitlementPolicy,
  MacosPreloginStatus,
  MeshNodeSummary,
  OfficialRelayNodeCert,
  PrivateCloudStatusView,
  PublicChangelogEntry,
  RelayLinkMode,
  RemoteMcpGatewayStatus,
  SecurityAuditRecord,
  SelfHostedRelayNode,
  TrustedControllerEntry,
  WindowsPreloginStatus,
} from "../types/remote";
import type { AppLockConfig } from "./MobileAppLockOverlay";
import {
  AppUpdateCard,
  OfficialAnnouncementsPanel,
  useOfficialAnnouncementsState,
} from "./UpdateAndAnnouncementCenter";
import { WebLocalStateCard } from "./WebLocalStateCard";
import {
  AddSelfHostedRelayModal,
  SelfHostedRelayQuickDeployCard,
} from "./SelfHostedRelayDeployModal";
import {
  loadStageShortcutPreferences,
  saveStageShortcutPreferences,
  STAGE_PREFS_STORAGE_KEY,
  STAGE_PREFS_SYNC_EVENT,
  type MobileStageOrientationMode,
  type StageShortcutPreferences,
} from "../utils/stageViewportPreferences";

export type SettingsMenuSection =
  | "account"
  | "announcements"
  | "private_net"
  | "security"
  | "general"
  | "about";

interface SettingsCenterViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile: boolean;
  initialMenuSection?: SettingsMenuSection;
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
  onCopyPeerId?: (code: string) => void;
  onOpenAddPeerModal?: () => void;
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
  themePrefs?: ThemePreferencesV2;
  onChangeThemePrefs?: (next: ThemePreferencesV2) => void;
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
    lanOnlyMode?: boolean;
    guardBannerMode?: string;
  }) => void;
  onOpenMobileAutostartWizard?: () => void;
  onRequestCapturePerm: () => void;
  onOpenA11yWizard: () => void;
  onOpenRestrictedSettings: () => void;
  onOpenHarmonyPureMode?: () => void;
  onRequestWindowsFirewall?: () => void;
  onRequestWindowsAdmin?: () => void;
  onSaveAgentPin: (pin: string | null) => void;
  onUpdateSecurityOptions: (opts: {
    dynamicTokenEnabled?: boolean;
    manualApprovalEnabled?: boolean;
    requireVerifyForSameAccount?: boolean;
  }) => void;
  onUpdateTerminalAndMcpOptions?: (opts: {
    allowRemoteTerminal?: boolean;
    allowGuestPowerControl?: boolean;
    mcpAllowed?: boolean;
    mcpAllowTerminalExec?: boolean;
    mcpAllowFileRead?: boolean;
    mcpAllowFileWrite?: boolean;
    mcpAllowScreenCapture?: boolean;
    mcpAllowGuiInput?: boolean;
  }) => void;
  onRotateDynamicToken: () => void;
  onCopyDynamicToken: (token: string) => void;
  onRefreshAgentStatus: () => void;
  onRemoveSelfHostedRelay: (id: string) => void;
  onUpdateSelfHostedRelayLinkMode?: (id: string, linkMode: RelayLinkMode) => void;
  onAddSelfHostedRelay?: (params: {
    name: string;
    wsUrl: string;
    accessToken: string;
    serverPubkeyHex: string;
    linkMode: RelayLinkMode;
  }) => Promise<void>;
  onShowToast?: (msg: string) => void;
  onOpenAddModal: () => void;
  onOpenAboutFeedback?: (tab: "about" | "feedback" | "history") => void;
  settingsBackHandlerRef?: React.MutableRefObject<(() => boolean) | null>;
  settingsResetRootRef?: React.MutableRefObject<(() => void) | null>;
  localAvatar?: string;
  onOpenAvatarPicker?: () => void;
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
  if (clean.length === 6) {
    return `${clean.slice(0, 3)} ${clean.slice(3)}`;
  }
  if (clean.length === 8) {
    return `${clean.slice(0, 4)}-${clean.slice(4)}`;
  }
  return clean;
}

export function SettingsCenterView(props: SettingsCenterViewProps) {
  const {
    t,
    isMobile,
    initialMenuSection = "account",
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
    onCopyPeerId,
    onOpenAddPeerModal,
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
    onOpenHarmonyPureMode,
    onRequestWindowsFirewall,
    onRequestWindowsAdmin,
    onSaveAgentPin,
    onUpdateSecurityOptions,
    onRotateDynamicToken,
    onCopyDynamicToken,
    onRefreshAgentStatus,
    onRemoveSelfHostedRelay,
    onUpdateSelfHostedRelayLinkMode,
    onAddSelfHostedRelay,
    onShowToast,
    onOpenAddModal,
    onOpenAboutFeedback,
    settingsBackHandlerRef,
    settingsResetRootRef,
    localAvatar = "",
    onOpenAvatarPicker,
  } = props;

  const [activeMenu, setActiveMenu] = useState<SettingsMenuSection>(initialMenuSection);
  const [addSelfHostedModalOpen, setAddSelfHostedModalOpen] = useState(false);
  const [mobileSubpage, setMobileSubpage] = useState<SettingsMenuSection | null>(() =>
    isMobile && props.initialMenuSection ? props.initialMenuSection : null
  );
  const edgeSwipeStartRef = useRef<{ x: number; y: number } | null>(null);

  useEffect(() => {
    setActiveMenu(initialMenuSection);
    if (isMobile && props.initialMenuSection) {
      setMobileSubpage(props.initialMenuSection);
    }
  }, [initialMenuSection, isMobile, props.initialMenuSection]);

  const openMobileSubpage = (sec: SettingsMenuSection) => {
    triggerHapticSafe("light");
    setActiveMenu(sec);
    setMobileSubpage(sec);
  };

  useEffect(() => {
    if (!settingsBackHandlerRef) return;
    if (isMobile && mobileSubpage !== null) {
      settingsBackHandlerRef.current = () => {
        triggerHapticSafe("light");
        setMobileSubpage(null);
        return true;
      };
    } else {
      settingsBackHandlerRef.current = null;
    }
    return () => {
      if (settingsBackHandlerRef) settingsBackHandlerRef.current = null;
    };
  }, [isMobile, mobileSubpage, settingsBackHandlerRef]);

  useEffect(() => {
    if (!settingsResetRootRef) return;
    settingsResetRootRef.current = () => {
      setMobileSubpage(null);
    };
    return () => {
      if (settingsResetRootRef) settingsResetRootRef.current = null;
    };
  }, [settingsResetRootRef]);

  const selfDeviceId =
    agentHostStatus?.host_id || account?.device_id || privateCloud?.device_id || "";
  const [deviceNameDraft, setDeviceNameDraft] = useState<string>(
    agentHostStatus?.host_name ?? ""
  );
  const [confirmSignOutDeviceId, setConfirmSignOutDeviceId] = useState<string | null>(null);
  const [dynNetProfile, setDynNetProfile] = useState<DynamicNetworkProfile | null>(null);
  const [syncingNetProfile, setSyncingNetProfile] = useState(false);
  const [preferOfficialRelayOnly, setPreferOfficialRelayOnly] = useState(false);

  useEffect(() => {
    void remoteApi
      .getUiPreferences()
      .then((prefs) => {
        setPreferOfficialRelayOnly(Boolean(prefs?.prefer_official_relay_only));
      })
      .catch(() => {});
  }, []);

  const handleTogglePreferOfficialRelayOnly = useCallback((next: boolean) => {
    setPreferOfficialRelayOnly(next);
    void remoteApi.syncUiPreferences(null, null, next).catch(() => {});
  }, []);
  const [mcpGateway, setMcpGateway] = useState<RemoteMcpGatewayStatus | null>(null);
  const [mcpCopiedNotice, setMcpCopiedNotice] = useState(false);
  const [mcpEmergencyPaused, setMcpEmergencyPaused] = useState(false);
  const [mcpAuditExpanded, setMcpAuditExpanded] = useState(false);
  const [mcpAuditEntries, setMcpAuditEntries] = useState<Record<string, unknown>[]>([]);
  const [mcpAuditLoading, setMcpAuditLoading] = useState(false);
  const [trustedControllers, setTrustedControllers] = useState<TrustedControllerEntry[]>([]);
  const [secAuditExpanded, setSecAuditExpanded] = useState(false);
  const [secAuditEntries, setSecAuditEntries] = useState<SecurityAuditRecord[]>([]);

  const refreshTrustedControllers = useCallback(() => {
    void remoteApi
      .listTrustedControllers()
      .then(setTrustedControllers)
      .catch(() => {});
  }, []);

  const refreshSecurityAuditLogs = useCallback(() => {
    void remoteApi
      .listSecurityAuditLogs(60)
      .then(setSecAuditEntries)
      .catch(() => {});
  }, []);

  useEffect(() => {
    refreshTrustedControllers();
  }, [refreshTrustedControllers, agentHostStatus?.trusted_controller_count]);

  const handleToggleMcpHumanPause = useCallback(
    async (forcePause?: boolean) => {
      const nextPaused = forcePause !== undefined ? forcePause : !mcpEmergencyPaused;
      try {
        const states = await remoteApi.getMcpControlStates().catch(() => []);
        const targetHostIds = Array.from(
          new Set(["__global__", ...states.map((s) => s.host_id).filter(Boolean)])
        );
        await Promise.all(
          targetHostIds.map((hid) =>
            remoteApi.setMcpHumanPause(hid, nextPaused).catch(() => null)
          )
        );
        setMcpEmergencyPaused(nextPaused);
        window.dispatchEvent(new CustomEvent("kuku-mcp-pause-changed"));
      } catch {
        // ignore transient errors
      }
    },
    [mcpEmergencyPaused]
  );

  const loadMcpAuditLogs = useCallback(async () => {
    setMcpAuditLoading(true);
    try {
      const list = await remoteApi.getMcpAuditRecent(50);
      setMcpAuditEntries(list);
    } catch {
      setMcpAuditEntries([]);
    } finally {
      setMcpAuditLoading(false);
    }
  }, []);

  useEffect(() => {
    if (isMobile) return;
    const syncPauseState = () => {
      void remoteApi
        .getMcpControlStates()
        .then((states) => {
          setMcpEmergencyPaused(states.some((s) => s.paused));
        })
        .catch(() => {});
    };
    syncPauseState();
    window.addEventListener("kuku-mcp-pause-changed", syncPauseState);
    return () => window.removeEventListener("kuku-mcp-pause-changed", syncPauseState);
  }, [isMobile]);
  const [macPrelogin, setMacPrelogin] = useState<MacosPreloginStatus | null>(null);
  const [macPreloginBusy, setMacPreloginBusy] = useState(false);
  const [macPreloginMsg, setMacPreloginMsg] = useState<string | null>(null);
  const [winPrelogin, setWinPrelogin] = useState<WindowsPreloginStatus | null>(null);
  const [winPreloginBusy, setWinPreloginBusy] = useState(false);
  const [winPreloginMsg, setWinPreloginMsg] = useState<string | null>(null);

  const isMacDesktop =
    !isMobile &&
    (desktopPermissions?.platform === "macos" || flavorInfo?.os_platform === "macos");
  const isWinDesktop =
    !isMobile &&
    (desktopPermissions?.platform === "windows" || flavorInfo?.os_platform === "windows");
  const isIosMobile = isMobile && (flavorInfo?.os_platform === "ios" || isIosClient());

  useEffect(() => {
    void remoteApi
      .getDynamicNetworkProfile()
      .then((prof) => setDynNetProfile(prof))
      .catch(() => {});
    if (!isMobile && activeMenu === "security") {
      void remoteApi
        .getMcpGatewayStatus()
        .then((st) => setMcpGateway(st))
        .catch(() => {});
      void remoteApi
        .getMcpControlStates()
        .then((states) => setMcpEmergencyPaused(states.some((s) => s.paused)))
        .catch(() => {});
    }
    if (isMacDesktop && (activeMenu === "security" || activeMenu === "general")) {
      void remoteApi
        .getMacosPreloginStatus()
        .then((st) => setMacPrelogin(st))
        .catch(() => {});
    }
    if (isWinDesktop && (activeMenu === "security" || activeMenu === "general")) {
      void remoteApi
        .getWindowsPreloginStatus()
        .then((st) => setWinPrelogin(st))
        .catch(() => {});
    }
  }, [activeMenu, isMobile, isMacDesktop, isWinDesktop]);

  const handleSyncDynamicNetworkProfile = async () => {
    if (syncingNetProfile) return;
    setSyncingNetProfile(true);
    try {
      const updated = await remoteApi.syncDynamicNetworkProfile();
      setDynNetProfile(updated);
    } catch {
      // Fall back to local runtime snapshot
      try {
        setDynNetProfile(await remoteApi.getDynamicNetworkProfile());
      } catch {}
    } finally {
      setSyncingNetProfile(false);
    }
  };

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

  const { unreadCount: unreadAnnouncementCount } = useOfficialAnnouncementsState();

  const menuItems: Array<{
    key: SettingsMenuSection;
    label: string;
    badge?: boolean;
    unreadBadge?: number;
  }> = [
    {
      key: "account",
      label: t("mobile.settingsMenuAccount"),
      badge: Boolean(account?.signed_in && account?.cloud_online),
    },
    {
      key: "announcements",
      label: t("proHome.menuAnnouncements"),
      unreadBadge: unreadAnnouncementCount,
    },
    {
      key: "private_net",
      label: t("mobile.settingsMenuPrivateNet"),
      badge: Boolean(privateCloud?.enabled),
    },
    {
      key: "security",
      label: t("mobile.settingsMenuSecurity"),
      badge: Boolean(agentHostStatus?.listening),
    },
    {
      key: "general",
      label: t("mobile.settingsMenuGeneral"),
    },
    {
      key: "about",
      label: t("mobile.settingsMenuAbout"),
    },
  ];

  const handleCopyLocalPeer = (code: string) => {
    if (onCopyPeerId) {
      onCopyPeerId(code);
      return;
    }
    void copyTextSafe(code);
  };

  const [remoteChangelogs, setRemoteChangelogs] = useState<PublicChangelogEntry[] | null>(null);
  const [stagePrefs, setStagePrefs] = useState<StageShortcutPreferences>(() =>
    loadStageShortcutPreferences()
  );
  const isZhLocale = language.toLowerCase().startsWith("zh");

  useEffect(() => {
    const syncPrefs = () => setStagePrefs(loadStageShortcutPreferences());
    const onStorage = (ev: StorageEvent) => {
      if (!ev.key || ev.key === STAGE_PREFS_STORAGE_KEY) {
        syncPrefs();
      }
    };
    window.addEventListener("storage", onStorage);
    window.addEventListener(STAGE_PREFS_SYNC_EVENT, syncPrefs);
    return () => {
      window.removeEventListener("storage", onStorage);
      window.removeEventListener(STAGE_PREFS_SYNC_EVENT, syncPrefs);
    };
  }, []);

  const updateStagePrefs = useCallback((patch: Partial<StageShortcutPreferences>) => {
    setStagePrefs((prev) => saveStageShortcutPreferences({ ...prev, ...patch }));
  }, []);

  useEffect(() => {
    let cancelled = false;
    remoteApi
      .fetchAppChangelogs()
      .then((list) => {
        if (!cancelled && Array.isArray(list) && list.length > 0) {
          setRemoteChangelogs(list);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [activeMenu === "about"]);

  const changelogPreview = useMemo(() => {
    if (remoteChangelogs && remoteChangelogs.length > 0) {
      return remoteChangelogs.map((cl) => ({
        version: cl.version,
        date: cl.date,
        title: isZhLocale ? cl.title_zh || cl.title_en : cl.title_en || cl.title_zh,
        items:
          isZhLocale
            ? cl.items_zh && cl.items_zh.length > 0
              ? cl.items_zh
              : cl.items_en
            : cl.items_en && cl.items_en.length > 0
              ? cl.items_en
              : cl.items_zh,
      }));
    }
    return [
      {
        version: flavorInfo?.app_version ?? "0.1.8.0021",
        date: "2026-12-01",
        title: t("app.cl018Title"),
        items: [
          t("app.cl018Item1"),
          t("app.cl018Item2"),
          t("app.cl018Item3"),
          t("app.cl018Item4"),
        ],
      },
      {
        version: "0.1.7",
        date: "2026-11-22",
        title: t("app.cl017Title"),
        items: [t("app.cl017Item1"), t("app.cl017Item2")],
      },
    ];
  }, [remoteChangelogs, isZhLocale, flavorInfo?.app_version, t]);

  if (isMobile && mobileSubpage === null) {
    const totalBoundCount = (cloudNodes ?? []).length;
    const onlineBoundCount = (cloudNodes ?? []).filter((n) => n.online).length;
    const localCodeRaw = privateCloud?.peer_code ?? "";
    const formattedLocalCode = localCodeRaw
      ? localCodeRaw.replace(/(\d{3})(?=\d)/g, "$1 ")
      : agentHostStatus?.host_name || "— — —";
    const currentLocaleName =
      locales.find((l) => l.code === language)?.nativeName ?? language;
    const userTitle = account?.signed_in
      ? account.display_name || account.email || t("mobile.tabMe")
      : t("me.loginTitle");
    const effectiveAvatar = resolveEffectiveAvatar(account, localAvatar);
    const avatarSeed = account?.email || account?.device_id || "kuku";

    return (
      <section className="kr-me-hub kr-scroll">
        {/* Native Mobile Top Title Bar */}
        <div className="kr-me-topbar">
          <h1 className="kr-me-topbar-title">{t("mobile.tabMe")}</h1>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              className="kr-btn"
              style={{ width: 34, height: 34, minHeight: 34, padding: 0, borderRadius: 999 }}
              aria-label={theme === "dark" ? t("app.themeLight") : t("app.themeDark")}
              onClick={() => {
                triggerHapticSafe("light");
                setTheme(theme === "dark" ? "light" : "dark");
              }}
            >
              {theme === "dark" ? <SunIcon size={16} /> : <MoonIcon size={16} />}
            </button>
            <button
              type="button"
              className="kr-btn"
              style={{ width: 34, height: 34, minHeight: 34, padding: 0, borderRadius: 999 }}
              aria-label={t("mobile.qrDirectBtn")}
              onClick={() => {
                triggerHapticSafe("light");
                onOpenQrScanner();
              }}
            >
              <ScanConnectIcon size={16} />
            </button>
          </div>
        </div>

        {/* Hero Account Profile Card */}
        <div className="kr-me-hero-card">
          <button
            type="button"
            className="kr-me-hero-main"
            onClick={() => {
              if (account?.signed_in) {
                openMobileSubpage("account");
              } else {
                triggerHapticSafe("light");
                onOpenAuthModal("login");
              }
            }}
          >
            <span
              role="button"
              tabIndex={0}
              onClick={(e) => {
                if (onOpenAvatarPicker) {
                  e.stopPropagation();
                  triggerHapticSafe("light");
                  onOpenAvatarPicker();
                }
              }}
              onKeyDown={(e) => {
                if ((e.key === "Enter" || e.key === " ") && onOpenAvatarPicker) {
                  e.preventDefault();
                  e.stopPropagation();
                  onOpenAvatarPicker();
                }
              }}
              style={{ flexShrink: 0, cursor: "pointer" }}
            >
              <UserAvatar
                avatar={effectiveAvatar}
                seed={avatarSeed}
                size={52}
                signedIn={Boolean(account?.signed_in || effectiveAvatar)}
                online={Boolean(account?.cloud_online)}
                showOnlineDot={Boolean(account?.signed_in)}
              />
            </span>
            <div style={{ flex: 1, minWidth: 0, textAlign: "left" }}>
              <div className="kr-me-hero-name">{userTitle}</div>
              <div className="kr-me-hero-sub">
                {account?.signed_in
                  ? t("me.boundDevicesStat", {
                      total: totalBoundCount,
                      online: onlineBoundCount,
                    })
                  : t("me.loginDesc")}
              </div>
            </div>
            <span className="kr-me-chevron">›</span>
          </button>

          <div className="kr-me-hero-actions">
            <button
              type="button"
              className="kr-me-hero-action-btn"
              onClick={() => {
                triggerHapticSafe("light");
                onOpenQrScanner();
              }}
            >
              <span>⌁</span>
              <span>{t("me.scanBtn")}</span>
            </button>
            <span className="kr-me-hero-divider" />
            <button
              type="button"
              className="kr-me-hero-action-btn"
              onClick={() => {
                triggerHapticSafe("light");
                (onOpenAddPeerModal ?? onOpenAddModal)();
              }}
            >
              <span>＋</span>
              <span>{t("me.addDeviceBtn")}</span>
            </button>
          </div>
        </div>

        {/* Local Peer ID & Hosting Quick Strip */}
        <div className="kr-me-local-card">
          <div style={{ minWidth: 0, flex: 1 }}>
            <div style={{ fontSize: 11, color: "var(--text-secondary)" }}>
              {t("proHome.assistLocalIdLabel")}
            </div>
            <div className="kr-me-local-id">{formattedLocalCode}</div>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            <button
              type="button"
              className={`kr-status-pill ${agentHostStatus?.listening ? "online" : "offline"}`}
              style={{ border: "none", cursor: "pointer", height: 26, padding: "0 9px" }}
              onClick={() => openMobileSubpage("security")}
            >
              {agentHostStatus?.listening ? t("me.hostingOn") : t("me.hostingOff")}
            </button>
            {localCodeRaw && (
              <button
                type="button"
                className="kr-btn"
                style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
                onClick={() => {
                  triggerHapticSafe("light");
                  handleCopyLocalPeer(localCodeRaw);
                }}
              >
                {t("hosts.copyBtn")}
              </button>
            )}
          </div>
        </div>

        {/* Group 1: Account, Security & Private Network */}
        <div className="kr-me-group-card">
          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("account")}
          >
            <span className="kr-me-cell-icon" style={{ background: "rgba(59, 130, 246, 0.16)", color: "#3b82f6" }}>
              👤
            </span>
            <span className="kr-me-cell-title">{t("mobile.settingsMenuAccount")}</span>
            <span className="kr-me-cell-right">
              {account?.signed_in && account?.cloud_online && (
                <span className="kr-me-dot online" />
              )}
              <span className="kr-me-cell-val">
                {account?.signed_in
                  ? account.email || account.display_name || ""
                  : t("me.notSignedIn")}
              </span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>

          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("security")}
          >
            <span className="kr-me-cell-icon" style={{ background: "rgba(16, 185, 129, 0.16)", color: "#10b981" }}>
              🛡️
            </span>
            <span className="kr-me-cell-title">{t("mobile.settingsMenuSecurity")}</span>
            <span className="kr-me-cell-right">
              <span className="kr-me-cell-val">
                {appLockConfig.enabled
                  ? t("me.appLockEnabled")
                  : agentHostStatus?.listening
                  ? t("me.hostingOn")
                  : t("me.tapToConfigure")}
              </span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>

          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("private_net")}
          >
            <span className="kr-me-cell-icon" style={{ background: "var(--accent-soft)", color: "var(--accent-text)" }}>
              🌐
            </span>
            <span className="kr-me-cell-title">{t("mobile.settingsMenuPrivateNet")}</span>
            <span className="kr-me-cell-right">
              <span className="kr-me-cell-val">
                {privateCloud?.enabled
                  ? t("me.privateNetOn")
                  : selfHostedNodes.length > 0
                  ? t("me.relayCount", { count: selfHostedNodes.length })
                  : t("me.officialNet")}
              </span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>
        </div>

        {/* Group 2: Announcements & General Preferences */}
        <div className="kr-me-group-card">
          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("announcements")}
          >
            <span className="kr-me-cell-icon" style={{ background: "rgba(245, 158, 11, 0.16)", color: "#f59e0b" }}>
              📢
            </span>
            <span className="kr-me-cell-title">{t("proHome.menuAnnouncements")}</span>
            <span className="kr-me-cell-right">
              {unreadAnnouncementCount > 0 ? (
                <span className="kr-me-unread-badge">{unreadAnnouncementCount}</span>
              ) : (
                <span className="kr-me-cell-val">{t("me.latestUpdates")}</span>
              )}
              <span className="kr-me-chevron">›</span>
            </span>
          </button>

          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("general")}
          >
            <span className="kr-me-cell-icon" style={{ background: "var(--accent-soft)", color: "var(--accent-text)" }}>
              ⚙️
            </span>
            <span className="kr-me-cell-title">{t("mobile.settingsMenuGeneral")}</span>
            <span className="kr-me-cell-right">
              <span className="kr-me-cell-val">
                {theme === "dark" ? t("app.themeDark") : t("app.themeLight")} · {currentLocaleName}
              </span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>
        </div>

        {/* Group 3: Feedback & About */}
        <div className="kr-me-group-card">
          <button
            type="button"
            className="kr-me-cell"
            onClick={() => {
              triggerHapticSafe("light");
              onOpenAboutFeedback?.("feedback");
            }}
          >
            <span className="kr-me-cell-icon" style={{ background: "rgba(236, 72, 153, 0.16)", color: "#ec4899" }}>
              💬
            </span>
            <span className="kr-me-cell-title">{t("me.menuFeedback")}</span>
            <span className="kr-me-cell-right">
              <span className="kr-me-cell-val">{t("me.feedbackSub")}</span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>

          <button
            type="button"
            className="kr-me-cell"
            onClick={() => openMobileSubpage("about")}
          >
            <span className="kr-me-cell-icon" style={{ background: "rgba(14, 165, 233, 0.16)", color: "#0ea5e9" }}>
              ℹ️
            </span>
            <span className="kr-me-cell-title">{t("mobile.settingsMenuAbout")}</span>
            <span className="kr-me-cell-right">
              <span className="kr-me-cell-val">
                v{flavorInfo?.app_version ?? "0.1.8"}
              </span>
              <span className="kr-me-chevron">›</span>
            </span>
          </button>
        </div>
      </section>
    );
  }

  const activeMobileTitle =
    menuItems.find((m) => m.key === (mobileSubpage ?? activeMenu))?.label ??
    t("mobile.tabMe");

  return (
    <div
      style={{
        flex: 1,
        minHeight: 0,
        display: "flex",
        flexDirection: isMobile ? "column" : "row",
        overflow: "hidden",
      }}
    >
      {/* Left Sidebar Menu on Desktop / Native Level-2 Sticky Sub-Header on Mobile */}
      {isMobile ? (
        <header className="kr-me-subbar">
          <button
            type="button"
            className="kr-me-subbar-back"
            onClick={() => {
              triggerHapticSafe("light");
              setMobileSubpage(null);
            }}
          >
            <span style={{ fontSize: 18, lineHeight: 1 }}>‹</span>
            <span>{t("mobile.tabMe")}</span>
          </button>
          <div className="kr-me-subbar-title">{activeMobileTitle}</div>
          <div style={{ width: 64, flexShrink: 0 }} />
        </header>
      ) : (
        <aside
          style={{
            width: 200,
            flexShrink: 0,
            background: "var(--bg-chrome)",
            borderRight: "1px solid var(--border-subtle)",
            padding: "16px 12px",
            display: "flex",
            flexDirection: "column",
            justifyContent: "space-between",
            gap: 12,
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
            <div
              style={{
                padding: "2px 10px 8px",
                fontSize: 13,
                fontWeight: 700,
                color: "var(--text-muted)",
              }}
            >
              {t("mobile.aboutAndSecurity")}
            </div>
            {menuItems.map((item) => (
              <button
                key={item.key}
                type="button"
                className={`kr-nav-item ${activeMenu === item.key ? "active" : ""}`}
                style={{ height: 38, fontSize: 13, justifyContent: "space-between" }}
                onClick={() => setActiveMenu(item.key)}
              >
                <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {item.label}
                </span>
                {(item.unreadBadge ?? 0) > 0 ? (
                  <span
                    style={{
                      minWidth: 18,
                      height: 18,
                      padding: "0 5px",
                      borderRadius: 999,
                      background: "#ef4444",
                      color: "#ffffff",
                      fontSize: 11,
                      fontWeight: 700,
                      lineHeight: "18px",
                      textAlign: "center",
                      flexShrink: 0,
                    }}
                  >
                    {item.unreadBadge}
                  </span>
                ) : (
                  item.badge && (
                    <span
                      style={{
                        width: 7,
                        height: 7,
                        borderRadius: 999,
                        background: activeMenu === item.key ? "#ffffff" : "var(--online)",
                        flexShrink: 0,
                      }}
                    />
                  )
                )}
              </button>
            ))}
          </div>

          <div
            style={{
              borderTop: "1px solid var(--border-subtle)",
              paddingTop: 10,
              paddingLeft: 6,
              paddingRight: 6,
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 6,
            }}
          >
            <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              v{flavorInfo?.app_version ?? "0.1.8.0010"}
            </span>
            <button
              type="button"
              className="kr-btn primary"
              style={{ height: 26, minHeight: 26, padding: "0 9px", fontSize: 11.5 }}
              onClick={() => onOpenAboutFeedback?.("feedback")}
            >
              {t("app.feedbackShortMini")}
            </button>
          </div>
        </aside>
      )}

      {/* Right Focused Content Panel */}
      <div
        className={`kr-scroll${isMobile ? " kr-me-subpage-body" : ""}`}
        style={{
          flex: 1,
          minHeight: 0,
          padding: isMobile ? "14px 16px 28px" : "20px 24px",
        }}
        onTouchStart={
          isMobile
            ? (e) => {
                if (e.touches.length === 1 && e.touches[0].clientX <= 32) {
                  edgeSwipeStartRef.current = {
                    x: e.touches[0].clientX,
                    y: e.touches[0].clientY,
                  };
                } else {
                  edgeSwipeStartRef.current = null;
                }
              }
            : undefined
        }
        onTouchEnd={
          isMobile
            ? (e) => {
                const start = edgeSwipeStartRef.current;
                edgeSwipeStartRef.current = null;
                if (!start || e.changedTouches.length === 0) return;
                const tEnd = e.changedTouches[0];
                const dx = tEnd.clientX - start.x;
                const dy = tEnd.clientY - start.y;
                if (dx > 68 && Math.abs(dy) < 48) {
                  triggerHapticSafe("light");
                  setMobileSubpage(null);
                }
              }
            : undefined
        }
      >
        <div
          style={{
            maxWidth: 680,
            display: "flex",
            flexDirection: "column",
            gap: 14,
          }}
        >
          {/* ================= 1. ACCOUNT & MY DEVICES ================= */}
          {activeMenu === "account" && (
            <>
              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("mobile.meAccountSection")}</span>
                  <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                    v{flavorInfo?.app_version ?? "0.1.8.0010"}
                  </span>
                </div>
                {account?.signed_in ? (
                  <>
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                        <UserAvatar
                          avatar={resolveEffectiveAvatar(account, localAvatar)}
                          seed={account.email || account.device_id || "kuku"}
                          size={44}
                          signedIn
                          online={Boolean(account.cloud_online)}
                          showOnlineDot
                        />
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 14.5, fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                            {account.display_name ?? account.email}
                          </div>
                          {account.email && (
                            <div style={{ fontSize: 12, color: "var(--text-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                              {account.email}
                            </div>
                          )}
                        </div>
                      </div>
                      {onOpenAvatarPicker && (
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 32, minHeight: 32, padding: "0 10px", fontSize: 12, flexShrink: 0 }}
                          onClick={() => {
                            triggerHapticSafe("light");
                            onOpenAvatarPicker();
                          }}
                        >
                          {t("avatar.editEntryBtn")}
                        </button>
                      )}
                    </div>
                    {account.cloud_url && (
                      <div
                        style={{
                          fontSize: 12,
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          color: account.cloud_online
                            ? "var(--online-text)"
                            : account.cloud_error
                              ? "var(--danger-text)"
                              : "var(--text-secondary)",
                        }}
                      >
                        <span
                          style={{
                            width: 7,
                            height: 7,
                            borderRadius: 999,
                            background: account.cloud_online
                              ? "var(--online)"
                              : account.cloud_error
                                ? "var(--danger)"
                                : "#f59e0b",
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
                        color:
                          account.trust_mode === "temporary"
                            ? "#d97706"
                            : "var(--text-secondary)",
                        fontWeight: account.trust_mode === "temporary" ? 600 : 400,
                        lineHeight: 1.45,
                      }}
                    >
                      {account.trust_mode === "temporary"
                        ? t("kuku.trustBadgeTemp", { mins: account.temp_idle_timeout_mins ?? 30 })
                        : t("kuku.trustBadgeTrusted")}
                    </div>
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
                      <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 2 }}>
                        {account.cloud_url && (
                          <button className="kr-btn" onClick={onOpenAccountManage}>
                            {t("app.accountManageBtn")}
                          </button>
                        )}
                        <button className="kr-btn danger" onClick={onSignOut}>
                          {t("app.signOutBtn")}
                        </button>
                      </div>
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
                          <button
                            className="kr-btn primary"
                            style={{ flex: 1 }}
                            onClick={() => onOpenAuthModal("login")}
                          >
                            {t("app.modeLogin")}
                          </button>
                          <button
                            className="kr-btn"
                            style={{ flex: 1 }}
                            onClick={() => onOpenAuthModal("register")}
                          >
                            {t("app.modeRegister")}
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            className="kr-btn primary"
                            style={{ flex: 1 }}
                            onClick={() => onOpenAuthModal("qr")}
                          >
                            {t("kuku.modeQrTab")}
                          </button>
                          <button
                            className="kr-btn"
                            style={{ flex: 1 }}
                            onClick={() => onOpenAuthModal("login")}
                          >
                            {t("app.modeLogin")}
                          </button>
                        </>
                      )}
                    </div>
                  </>
                )}
              </div>

              {account?.signed_in &&
                (() => {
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
                        <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("kuku.myDevicesCardTitle")}</span>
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
                              <span
                                style={{
                                  fontSize: 13,
                                  fontWeight: 700,
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  whiteSpace: "nowrap",
                                }}
                              >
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
                                  <span
                                    style={{
                                      fontSize: 13,
                                      fontWeight: 600,
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                  >
                                    {dev.display_name}
                                  </span>
                                  <span
                                    className={`kr-status-pill ${isOnline ? "online" : "offline"}`}
                                    style={{ padding: "0 6px", fontSize: 10.5 }}
                                  >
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
              <WebLocalStateCard t={t} onAfterWipe={onSignOut} />
            </>
          )}

          {/* ================= 2. PRIVATE CLOUD & NETWORK RELAY ================= */}
          {activeMenu === "private_net" && (
            <>
              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                    flexWrap: "wrap",
                  }}
                >
                  <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("hosts.privateCloudTitle")}</span>
                  {privateCloud?.peer_code && (
                    <div
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        padding: "4px 8px",
                        borderRadius: 8,
                        background: "var(--bg-elevated)",
                        border: "1px solid var(--accent-border)",
                      }}
                    >
                      <span
                        style={{
                          fontSize: 12.5,
                          fontWeight: 700,
                          fontFamily: "ui-monospace, SFMono-Regular, monospace",
                          color: "var(--text-strong)",
                        }}
                      >
                        ID {privateCloud.peer_code.replace(/(\d{3})(?=\d)/g, "$1 ")}
                      </span>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11 }}
                        onClick={() => handleCopyLocalPeer(privateCloud.peer_code)}
                      >
                        {t("hosts.copyPeerIdBtn")}
                      </button>
                    </div>
                  )}
                </div>

                {privateCloud?.enabled ? (
                  <>
                    <div
                      style={{
                        fontSize: 12,
                        display: "flex",
                        alignItems: "center",
                        gap: 6,
                        color: "var(--online-text)",
                      }}
                    >
                      <span style={{ width: 7, height: 7, borderRadius: 999, background: "var(--online)" }} />
                      <span>{t("hosts.privateCloudOnline")}</span>
                    </div>
                    <div style={{ fontSize: 12, color: "var(--text-secondary)", wordBreak: "break-all" }}>
                      {privateCloud.ws_url}
                    </div>
                    <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                      {onOpenAddPeerModal && (
                        <button
                          type="button"
                          className="kr-btn primary"
                          style={{ flex: 1 }}
                          onClick={onOpenAddPeerModal}
                        >
                          {t("hosts.openAddPeerBtn")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="kr-btn danger"
                        style={{ flex: onOpenAddPeerModal ? undefined : 1 }}
                        disabled={privateBusy}
                        onClick={onClearPrivateCloud}
                      >
                        {t("hosts.privateCloudDisableBtn")}
                      </button>
                    </div>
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
                    <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                      <button
                        type="button"
                        className="kr-btn primary"
                        style={{ flex: 1 }}
                        disabled={privateBusy || !privateNodeInput.trim()}
                        onClick={onSavePrivateCloud}
                      >
                        {privateBusy ? t("hosts.connectingBtn") : t("hosts.privateCloudSaveBtn")}
                      </button>
                      {onOpenAddPeerModal && (
                        <button
                          type="button"
                          className="kr-btn"
                          onClick={onOpenAddPeerModal}
                        >
                          {t("hosts.openAddPeerBtn")}
                        </button>
                      )}
                    </div>
                    <details style={{ borderTop: "1px solid var(--border-subtle)", paddingTop: 8 }}>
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
                  </>
                )}
              </div>

              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("mobile.meRelaySection")}</span>
                  <button
                    type="button"
                    className="kr-btn"
                    onClick={() => setAddSelfHostedModalOpen(true)}
                  >
                    + {t("hosts.addSelfHostedBtn")}
                  </button>
                </div>

                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                    {t("hosts.officialNodeSelectLabel")}
                  </span>
                  <select
                    className="kr-input"
                    value={selectedOfficialNodeId}
                    onChange={(e) => setSelectedOfficialNodeId(e.target.value)}
                  >
                    <option value="">{t("hosts.officialNodeAuto")}</option>
                    {officialNodes.map((node) => {
                      const protoTag = node.supports_http_tunnel
                        ? "WSS + HTTPS"
                        : node.ws_url.toLowerCase().startsWith("wss://")
                          ? "WSS"
                          : "WS";
                      return (
                        <option key={node.node_id} value={node.node_id}>
                          {node.display_name} ({node.region}) · {protoTag}
                        </option>
                      );
                    })}
                  </select>
                  {isWebControllerRuntime() && officialNodes.length === 0 && (
                    <span style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.45 }}>
                      {t("hosts.officialNodeWebBuiltinHint")}
                    </span>
                  )}
                  {selectedOfficialNodeId &&
                    (() => {
                      const pickedOfficial = officialNodes.find(
                        (n) => n.node_id === selectedOfficialNodeId
                      );
                      if (!pickedOfficial) return null;
                      const httpsEndpoint =
                        pickedOfficial.https_url ??
                        (pickedOfficial.ws_url.toLowerCase().startsWith("wss://")
                          ? `https://${pickedOfficial.ws_url.slice("wss://".length)}`
                          : null);
                      return (
                        <div
                          style={{
                            fontSize: 11.5,
                            color: "var(--text-secondary)",
                            wordBreak: "break-all",
                            display: "flex",
                            flexDirection: "column",
                            gap: 2,
                          }}
                        >
                          <span>WS: {pickedOfficial.ws_url}</span>
                          {httpsEndpoint && <span>HTTPS: {httpsEndpoint}</span>}
                        </div>
                      );
                    })()}
                </div>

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
                {selfHostedNodes.map((sh) => {
                  const httpsAddr =
                    sh.https_url ??
                    sh.ws_url.replace(/^wss:\/\//i, "https://").replace(/^ws:\/\//i, "http://");
                  const modeVal: RelayLinkMode = sh.link_mode ?? "auto";
                  return (
                    <div
                      key={sh.id}
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 5,
                        padding: "7px 9px",
                        borderRadius: 8,
                        background: "var(--bg-elevated)",
                        border: "1px solid var(--border-subtle)",
                        fontSize: 12,
                        color: "var(--text-secondary)",
                      }}
                    >
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 6,
                        }}
                      >
                        <span
                          style={{
                            fontWeight: 600,
                            color: "var(--text-strong)",
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                          }}
                        >
                          {sh.name}
                        </span>
                        <button
                          className="kr-btn danger"
                          style={{ height: 24, padding: "0 8px", flexShrink: 0 }}
                          onClick={() => onRemoveSelfHostedRelay(sh.id)}
                        >
                          ×
                        </button>
                      </div>
                      <div
                        style={{
                          fontSize: 11,
                          color: "var(--text-muted)",
                          wordBreak: "break-all",
                          fontFamily: "ui-monospace, SFMono-Regular, monospace",
                        }}
                      >
                        {modeVal === "auto" ? `${sh.ws_url} · ${httpsAddr}` : httpsAddr}
                      </div>
                      {isWebControllerRuntime() && onUpdateSelfHostedRelayLinkMode && (
                        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                          <span style={{ fontSize: 11.5, flexShrink: 0 }}>
                            {t("hosts.relayLinkModeLabel")}:
                          </span>
                          <select
                            className="kr-input"
                            style={{ height: 28, minHeight: 28, fontSize: 11.5, padding: "0 6px" }}
                            value={modeVal}
                            onChange={(e) =>
                              onUpdateSelfHostedRelayLinkMode(
                                sh.id,
                                e.target.value as RelayLinkMode
                              )
                            }
                          >
                            <option value="auto">{t("hosts.relayLinkModeAuto")}</option>
                            <option value="https_stream">
                              {t("hosts.relayLinkModeHttpsStream")}
                            </option>
                            <option value="https_poll">{t("hosts.relayLinkModeHttpsPoll")}</option>
                          </select>
                        </div>
                      )}
                    </div>
                  );
                })}
                <label
                  style={{
                    display: "flex",
                    alignItems: "flex-start",
                    justifyContent: "space-between",
                    gap: 10,
                    marginTop: 4,
                    paddingTop: 8,
                    borderTop: "1px solid var(--border-subtle)",
                    cursor: "pointer",
                  }}
                >
                  <span style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                    <span style={{ fontSize: 13, fontWeight: 600 }}>
                      {t("hosts.preferOfficialRelayTitle")}
                    </span>
                    <span style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                      {t("hosts.preferOfficialRelayDesc")}
                    </span>
                  </span>
                  <input
                    type="checkbox"
                    checked={preferOfficialRelayOnly}
                    onChange={(e) => handleTogglePreferOfficialRelayOnly(e.target.checked)}
                    style={{ marginTop: 3, width: 16, height: 16, flexShrink: 0 }}
                  />
                </label>
              </div>
            </>
          )}

          {/* ================= 3. HOST & SECURITY PROTECTION ================= */}
          {activeMenu === "security" && (
            <>
              {isMobile && (
                <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("kuku.appLockCardTitle")}</span>
                    {appLockConfig.enabled && <span className="kr-status-pill online">ON</span>}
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

              {agentHostStatus?.supported &&
                (() => {
                  const isDesktopPerms = Boolean(desktopPermissions?.supported);
                  const screenGranted = isDesktopPerms
                    ? Boolean(
                        desktopPermissions?.screen_capture_granted ||
                          agentHostStatus.screen_capture_granted
                      )
                    : Boolean(agentHostStatus.screen_capture_granted);
                  const inputGranted = isDesktopPerms
                    ? Boolean(
                        desktopPermissions?.input_control_granted ||
                          agentHostStatus.input_control_granted
                      )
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
                  const desktopTerminalReady =
                    !isMobile && agentHostStatus.allow_remote_terminal !== false;
                  const permissionsReady = missingPerms.length === 0 || desktopTerminalReady;
                  const missingSeparator = language.startsWith("zh") ? "\u3001" : ", ";

                  return (
                    <div
                      className="kr-card"
                      style={{
                        display: "flex",
                        flexDirection: "column",
                        gap: 10,
                        borderColor: agentHostStatus.listening
                          ? "rgba(239, 68, 68, 0.4)"
                          : "var(--border-subtle)",
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("mobile.meShieldSection")}</span>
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

                      {(() => {
                        const lanPort = agentHostStatus.krp_port || 17582;
                        const lanIps = (agentHostStatus.local_lan_ips ?? []).filter((ip) =>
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
                        const hostNameStr = agentHostStatus.host_name?.trim() || "";
                        if (!primaryLanAddr && !hostNameStr) return null;
                        const copyTarget =
                          primaryLanAddr || (hostNameStr ? `${hostNameStr}:${lanPort}` : "");
                        return (
                          <div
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
                            <div style={{ flex: 1, minWidth: 0 }}>
                              <div
                                style={{
                                  fontSize: 11.5,
                                  fontWeight: 600,
                                  color: "var(--text-secondary)",
                                }}
                              >
                                {t("kuku.lanDirectInfoLabel")}
                              </div>
                              <div
                                style={{
                                  fontSize: 12.5,
                                  fontWeight: 600,
                                  fontVariantNumeric: "tabular-nums",
                                  color: "var(--text-strong)",
                                  marginTop: 2,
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
                                    color: "var(--text-muted)",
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
                                  onShowToast?.(t("kuku.lanDirectCopiedToast"));
                                }}
                              >
                                {t("kuku.lanDirectCopyBtn")}
                              </button>
                            )}
                          </div>
                        );
                      })()}

                      {!agentHostStatus.listening && missingPerms.length > 0 && (
                        <div style={{ fontSize: 11.5, color: "#d97706", lineHeight: 1.45 }}>
                          {t(
                            desktopTerminalReady
                              ? "mcpHost.terminalOnlyPermHint"
                              : "agentShield.permGateHint",
                            {
                              missing: missingPerms.join(missingSeparator),
                            }
                          )}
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
                        {!isIosMobile ? (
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
                        ) : (
                          <div
                            style={{
                              flex: 1,
                              padding: "8px 10px",
                              borderRadius: 9,
                              background: "var(--bg-elevated)",
                              border: "1px solid var(--border-subtle)",
                              fontSize: 11.5,
                              color: "var(--text-secondary)",
                              display: "flex",
                              alignItems: "center",
                            }}
                          >
                            {t("agentShield.iosScreenShareOnlyTag")}
                          </div>
                        )}
                      </div>
                      {isIosMobile && (
                        <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.45 }}>
                          {t("agentShield.iosFilesAppTip")}
                        </div>
                      )}

                      {desktopPermissions?.platform === "windows" && (
                        <div
                          style={{
                            display: "flex",
                            flexDirection: "column",
                            gap: 8,
                            padding: "10px 12px",
                            borderRadius: 9,
                            background: "var(--bg-elevated)",
                            border: "1px solid var(--border-subtle)",
                          }}
                        >
                          <div
                            style={{
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 10,
                            }}
                          >
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                                {t("kuku.winFirewallTitle")}
                              </div>
                              <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.4 }}>
                                {t("kuku.winFirewallDesc")}
                              </div>
                            </div>
                            <button
                              type="button"
                              className="kr-btn"
                              disabled={Boolean(desktopPermissions.firewall_ready)}
                              style={{
                                flexShrink: 0,
                                borderColor: desktopPermissions.firewall_ready
                                  ? "var(--online-border)"
                                  : undefined,
                                color: desktopPermissions.firewall_ready
                                  ? "var(--online-text)"
                                  : undefined,
                                cursor: desktopPermissions.firewall_ready ? "default" : "pointer",
                              }}
                              onClick={() => {
                                if (!desktopPermissions.firewall_ready) {
                                  onRequestWindowsFirewall?.();
                                }
                              }}
                            >
                              {desktopPermissions.firewall_ready
                                ? t("kuku.winFirewallReady")
                                : t("kuku.winFirewallBtn")}
                            </button>
                          </div>

                          <div
                            style={{
                              borderTop: "1px solid var(--border-subtle)",
                              paddingTop: 8,
                              display: "flex",
                              alignItems: "center",
                              justifyContent: "space-between",
                              gap: 10,
                            }}
                          >
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                                {t("kuku.winAdminTitle")}
                              </div>
                              <div style={{ fontSize: 11.5, color: "var(--text-muted)", lineHeight: 1.4 }}>
                                {t("kuku.winAdminDesc")}
                              </div>
                            </div>
                            <button
                              type="button"
                              className={desktopPermissions.is_elevated ? "kr-btn" : "kr-btn primary"}
                              disabled={Boolean(desktopPermissions.is_elevated)}
                              style={{
                                flexShrink: 0,
                                borderColor: desktopPermissions.is_elevated
                                  ? "var(--online-border)"
                                  : undefined,
                                color: desktopPermissions.is_elevated
                                  ? "var(--online-text)"
                                  : undefined,
                                cursor: desktopPermissions.is_elevated ? "default" : "pointer",
                              }}
                              onClick={() => {
                                if (!desktopPermissions.is_elevated) {
                                  onRequestWindowsAdmin?.();
                                }
                              }}
                            >
                              {desktopPermissions.is_elevated
                                ? t("kuku.winAdminReady")
                                : t("kuku.winAdminBtn")}
                            </button>
                          </div>
                        </div>
                      )}

                      {!isDesktopPerms && !isIosMobile && !inputGranted && (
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

                      {!isDesktopPerms && Boolean(agentHostStatus.harmony_os_compat) && (
                        <div
                          style={{
                            padding: "8px 10px",
                            borderRadius: 9,
                            background: "rgba(14, 165, 233, 0.10)",
                            border: "1px solid rgba(14, 165, 233, 0.35)",
                            display: "flex",
                            flexDirection: "column",
                            gap: 6,
                          }}
                        >
                          <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
                            {t("kuku.harmonyCompatGuideHint", {
                              ver: agentHostStatus.harmony_os_version ?? "4.x",
                            })}
                          </div>
                          <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                            {onOpenHarmonyPureMode && (
                              <button type="button" className="kr-btn" onClick={onOpenHarmonyPureMode}>
                                {t("kuku.harmonyPureModeBtn")}
                              </button>
                            )}
                            {onOpenMobileAutostartWizard && (
                              <button
                                type="button"
                                className="kr-btn"
                                onClick={onOpenMobileAutostartWizard}
                              >
                                {t("kuku.harmonyStartupGuardBtn")}
                              </button>
                            )}
                          </div>
                        </div>
                      )}

                      {/* Unified Coexisting Auth Policy Banner + Independent Dynamic Code & Custom Password Cards */}
                      <div
                        style={{
                          padding: "9px 11px",
                          borderRadius: 9,
                          background: "rgba(16, 185, 129, 0.11)",
                          border: "1px solid rgba(16, 185, 129, 0.36)",
                          fontSize: 11.5,
                          color: "var(--online-text)",
                          lineHeight: 1.5,
                          display: "flex",
                          flexDirection: "column",
                          gap: 3,
                        }}
                      >
                        <div style={{ fontWeight: 700 }}>
                          {t("kuku.secUnifiedPolicyBadgeTitle")}
                        </div>
                        <div style={{ color: "var(--text-secondary)", fontSize: 11 }}>
                          {t("kuku.secUnifiedPolicyBadgeDesc")}
                        </div>
                      </div>

                      {/* Card 1: 5-Minute Auto-Refreshing Dynamic Security Code */}
                      <div
                        style={{
                          borderTop: "1px solid var(--border-subtle)",
                          paddingTop: 10,
                          display: "flex",
                          flexDirection: "column",
                          gap: 8,
                        }}
                      >
                        <label
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 10,
                            cursor: "pointer",
                          }}
                        >
                          <div style={{ minWidth: 0 }}>
                            <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-strong)" }}>
                              {t("kuku.secDynCardTitle")}
                            </div>
                            <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                              {t("kuku.secDynCardDesc")}
                            </div>
                          </div>
                          <input
                            type="checkbox"
                            checked={Boolean(agentHostStatus.dynamic_token_enabled)}
                            onChange={(e) =>
                              onUpdateSecurityOptions({
                                dynamicTokenEnabled: e.target.checked,
                                manualApprovalEnabled: true,
                                requireVerifyForSameAccount: false,
                              })
                            }
                          />
                        </label>

                        {agentHostStatus.dynamic_token_enabled && (
                          <div
                            style={{
                              padding: "10px 12px",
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
                            <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                              <span
                                style={{
                                  fontSize: 16,
                                  fontWeight: 700,
                                  letterSpacing: "0.08em",
                                  fontFamily: "ui-monospace, SFMono-Regular, monospace",
                                  color: "var(--accent-text)",
                                }}
                              >
                                {agentHostStatus.dynamic_token
                                  ? formatDynamicTokenDisplay(agentHostStatus.dynamic_token)
                                  : "— — — —"}
                              </span>
                              <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                                {t("kuku.secDynamicTokenTtl", { time: tokenCountdown })}
                              </span>
                            </div>
                            <div style={{ display: "flex", gap: 6 }}>
                              {agentHostStatus.dynamic_token && (
                                <button
                                  type="button"
                                  className="kr-btn"
                                  style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
                                  onClick={() => onCopyDynamicToken(agentHostStatus.dynamic_token!)}
                                >
                                  {t("kuku.secDynamicTokenCopy")}
                                </button>
                              )}
                              <button
                                type="button"
                                className="kr-btn"
                                style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
                                onClick={onRotateDynamicToken}
                              >
                                {t("kuku.secDynamicTokenRotate")}
                              </button>
                            </div>
                          </div>
                        )}
                      </div>

                      {/* Card 2: Independent Custom Connection Password */}
                      {(() => {
                        const hasCustomPwd = Boolean(
                          agentHostStatus.has_custom_password ?? agentHostStatus.has_static_pin
                        );
                        return (
                          <div
                            style={{
                              borderTop: "1px solid var(--border-subtle)",
                              paddingTop: 10,
                              display: "flex",
                              flexDirection: "column",
                              gap: 8,
                            }}
                          >
                            <div
                              style={{
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 8,
                                flexWrap: "wrap",
                              }}
                            >
                              <div>
                                <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-strong)" }}>
                                  {t("kuku.secCustomPwdCardTitle")}
                                </div>
                                <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                                  {t("kuku.secCustomPwdCardDesc")}
                                </div>
                              </div>
                              <span
                                className={`kr-badge ${hasCustomPwd ? "online" : ""}`}
                                style={{ fontSize: 10.5 }}
                              >
                                {hasCustomPwd
                                  ? t("kuku.secCustomPwdBadgeSet")
                                  : t("kuku.secCustomPwdBadgeUnset")}
                              </span>
                            </div>

                            <div
                              style={{
                                padding: "10px 12px",
                                borderRadius: 9,
                                background: "var(--bg-elevated)",
                                border: `1px solid ${
                                  hasCustomPwd ? "var(--online-border)" : "var(--border-subtle)"
                                }`,
                                display: "flex",
                                gap: 6,
                                alignItems: "center",
                                flexWrap: "wrap",
                              }}
                            >
                              <input
                                className="kr-input"
                                type="password"
                                style={{ flex: "1 1 180px", minWidth: 0 }}
                                value={agentPinDraft}
                                onChange={(e) => setAgentPinDraft(e.target.value)}
                                placeholder={
                                  hasCustomPwd
                                    ? t("agentShield.pinSetPlaceholderActive")
                                    : t("agentShield.pinSectionLabel")
                                }
                              />
                              <button
                                type="button"
                                className="kr-btn primary"
                                disabled={agentPinDraft.trim().length < 4}
                                onClick={() => {
                                  onSaveAgentPin(agentPinDraft.trim());
                                }}
                              >
                                {hasCustomPwd
                                  ? t("kuku.secModifyCustomPwdBtn")
                                  : t("kuku.secSetCustomPwdBtn")}
                              </button>
                              {hasCustomPwd && (
                                <button
                                  type="button"
                                  className="kr-btn"
                                  onClick={() => {
                                    onSaveAgentPin("");
                                  }}
                                >
                                  {t("agentShield.pinClearBtn")}
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })()}

                      <div
                        style={{
                          borderTop: "1px solid var(--border-subtle)",
                          paddingTop: 9,
                          display: "flex",
                          flexDirection: "column",
                          gap: 8,
                        }}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <div style={{ minWidth: 0 }}>
                            <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                              {t("zeroTrust.trustedTitle", { count: trustedControllers.length })}
                            </div>
                            <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                              {t("zeroTrust.trustedDesc")}
                            </div>
                          </div>
                          {trustedControllers.length > 0 && (
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11 }}
                              onClick={() => {
                                void remoteApi
                                  .clearTrustedControllers()
                                  .then(() => {
                                    setTrustedControllers([]);
                                    props.onRefreshAgentStatus?.();
                                  })
                                  .catch(() => {});
                              }}
                            >
                              {t("zeroTrust.clearAllBtn")}
                            </button>
                          )}
                        </div>

                        {trustedControllers.length === 0 ? (
                          <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                            {t("zeroTrust.trustedEmpty")}
                          </div>
                        ) : (
                          <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                            {trustedControllers.map((tc) => (
                              <div
                                key={tc.pubkey_hex}
                                style={{
                                  padding: "7px 9px",
                                  borderRadius: 8,
                                  background: "var(--bg-elevated)",
                                  border: "1px solid var(--border-subtle)",
                                  display: "flex",
                                  alignItems: "center",
                                  justifyContent: "space-between",
                                  gap: 8,
                                }}
                              >
                                <div style={{ minWidth: 0 }}>
                                  <div
                                    style={{
                                      fontSize: 12,
                                      fontWeight: 600,
                                      overflow: "hidden",
                                      textOverflow: "ellipsis",
                                      whiteSpace: "nowrap",
                                    }}
                                  >
                                    {tc.display_name} · {tc.platform.toUpperCase()}
                                  </div>
                                  <div
                                    style={{
                                      fontSize: 10.5,
                                      color: "var(--text-muted)",
                                      fontFamily: "ui-monospace, SFMono-Regular, monospace",
                                    }}
                                  >
                                    {t("zeroTrust.fingerprintLabel", { fp: tc.pubkey_fingerprint })}
                                  </div>
                                </div>
                                <button
                                  type="button"
                                  className="kr-btn"
                                  style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11 }}
                                  onClick={() => {
                                    void remoteApi
                                      .revokeTrustedController(tc.pubkey_hex)
                                      .then((next) => {
                                        setTrustedControllers(next);
                                        props.onRefreshAgentStatus?.();
                                      })
                                      .catch(() => {});
                                  }}
                                >
                                  {t("zeroTrust.revokeBtn")}
                                </button>
                              </div>
                            ))}
                          </div>
                        )}

                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            marginTop: 2,
                          }}
                        >
                          <span style={{ fontSize: 12, fontWeight: 600 }}>
                            {t("zeroTrust.auditTitle")}
                          </span>
                          <div style={{ display: "flex", gap: 6 }}>
                            {secAuditExpanded && (
                              <button
                                type="button"
                                className="kr-btn"
                                style={{ height: 25, minHeight: 25, padding: "0 8px", fontSize: 11 }}
                                onClick={refreshSecurityAuditLogs}
                              >
                                {t("zeroTrust.auditRefreshBtn")}
                              </button>
                            )}
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ height: 25, minHeight: 25, padding: "0 8px", fontSize: 11 }}
                              onClick={() => {
                                const next = !secAuditExpanded;
                                setSecAuditExpanded(next);
                                if (next) {
                                  refreshSecurityAuditLogs();
                                }
                              }}
                            >
                              {t(secAuditExpanded ? "zeroTrust.auditHideBtn" : "zeroTrust.auditShowBtn")}
                            </button>
                          </div>
                        </div>

                        {secAuditExpanded && (
                          <div
                            style={{
                              maxHeight: 160,
                              overflowY: "auto",
                              padding: "6px 8px",
                              borderRadius: 8,
                              background: "var(--bg-elevated)",
                              border: "1px solid var(--border-subtle)",
                              display: "flex",
                              flexDirection: "column",
                              gap: 4,
                              fontSize: 10.5,
                              fontFamily: "ui-monospace, SFMono-Regular, monospace",
                            }}
                          >
                            {secAuditEntries.length === 0 ? (
                              <span style={{ color: "var(--text-muted)" }}>
                                {t("zeroTrust.auditEmpty")}
                              </span>
                            ) : (
                              secAuditEntries.slice(0, 40).map((ev, idx) => (
                                <div
                                  key={`${ev.ts_ms}-${idx}`}
                                  style={{
                                    color: "var(--text-secondary)",
                                    wordBreak: "break-all",
                                  }}
                                >
                                  [{new Date(ev.ts_ms).toLocaleTimeString()}] {ev.event}
                                  {ev.client_name ? ` · ${ev.client_name}` : ""}
                                  {ev.controller_fingerprint ? ` (${ev.controller_fingerprint})` : ""}
                                  {ev.detail ? ` · ${ev.detail}` : ""}
                                </div>
                              ))
                            )}
                          </div>
                        )}
                      </div>

                      {!isMobile && props.onUpdateTerminalAndMcpOptions && (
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
                            {t("mcpHost.sectionTitle")}
                          </div>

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
                                {t("mcpHost.allowRemoteTerminalTitle")}
                              </div>
                              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                                {t("mcpHost.allowRemoteTerminalDesc")}
                              </div>
                            </div>
                            <input
                              type="checkbox"
                              checked={agentHostStatus.allow_remote_terminal !== false}
                              onChange={(e) =>
                                props.onUpdateTerminalAndMcpOptions?.({
                                  allowRemoteTerminal: e.target.checked,
                                })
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
                                {t("bento.allowGuestPowerTitle")}
                              </div>
                              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                                {t("bento.allowGuestPowerDesc")}
                              </div>
                            </div>
                            <input
                              type="checkbox"
                              checked={Boolean(agentHostStatus.allow_guest_power_control)}
                              onChange={(e) =>
                                props.onUpdateTerminalAndMcpOptions?.({
                                  allowGuestPowerControl: e.target.checked,
                                })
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
                                {t("mcpHost.allowMcpTitle")}
                              </div>
                              <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                                {t("mcpHost.allowMcpDesc")}
                              </div>
                            </div>
                            <input
                              type="checkbox"
                              checked={Boolean(agentHostStatus.mcp_allowed)}
                              onChange={(e) =>
                                props.onUpdateTerminalAndMcpOptions?.({
                                  mcpAllowed: e.target.checked,
                                })
                              }
                            />
                          </label>

                          {agentHostStatus.mcp_allowed && (
                            <div
                              style={{
                                display: "grid",
                                gridTemplateColumns: "1fr 1fr",
                                gap: 8,
                                padding: "8px 10px",
                                borderRadius: 8,
                                background: "var(--bg-elevated)",
                                border: "1px solid var(--border-subtle)",
                                fontSize: 11.5,
                              }}
                            >
                              <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                                <input
                                  type="checkbox"
                                  checked={agentHostStatus.mcp_allow_terminal_exec !== false}
                                  onChange={(e) =>
                                    props.onUpdateTerminalAndMcpOptions?.({
                                      mcpAllowTerminalExec: e.target.checked,
                                    })
                                  }
                                />
                                <span>{t("mcpHost.scopeTerminal")}</span>
                              </label>
                              <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                                <input
                                  type="checkbox"
                                  checked={agentHostStatus.mcp_allow_file_read !== false}
                                  onChange={(e) =>
                                    props.onUpdateTerminalAndMcpOptions?.({
                                      mcpAllowFileRead: e.target.checked,
                                    })
                                  }
                                />
                                <span>{t("mcpHost.scopeFileRead")}</span>
                              </label>
                              <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                                <input
                                  type="checkbox"
                                  checked={Boolean(agentHostStatus.mcp_allow_file_write)}
                                  onChange={(e) =>
                                    props.onUpdateTerminalAndMcpOptions?.({
                                      mcpAllowFileWrite: e.target.checked,
                                    })
                                  }
                                />
                                <span>{t("mcpHost.scopeFileWrite")}</span>
                              </label>
                              <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                                <input
                                  type="checkbox"
                                  checked={Boolean(agentHostStatus.mcp_allow_screen_capture)}
                                  onChange={(e) =>
                                    props.onUpdateTerminalAndMcpOptions?.({
                                      mcpAllowScreenCapture: e.target.checked,
                                    })
                                  }
                                />
                                <span>{t("mcpHost.scopeScreenObserve")}</span>
                              </label>
                              <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                                <input
                                  type="checkbox"
                                  checked={Boolean(agentHostStatus.mcp_allow_gui_input)}
                                  onChange={(e) =>
                                    props.onUpdateTerminalAndMcpOptions?.({
                                      mcpAllowGuiInput: e.target.checked,
                                    })
                                  }
                                />
                                <span>{t("mcpHost.scopeGuiInput")}</span>
                              </label>
                            </div>
                          )}
                        </div>
                      )}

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

                        {(agentHostStatus.active_controllers?.length ?? 0) > 0 &&
                          onDisconnectActiveAgent && (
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
                              <span style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap", fontSize: 11.5, color: "var(--online-text)", fontWeight: 600 }}>
                                <span>
                                  {t("kuku.guardTitleMulti", {
                                    count: agentHostStatus.active_controllers!.length,
                                    name: agentHostStatus.active_controllers![0].client_name,
                                  })}
                                </span>
                                {(() => {
                                  const chip = resolveIncomingControllerTransport(
                                    t,
                                    agentHostStatus.active_controllers![0]
                                  );
                                  return (
                                    <span className={`kr-pro-transport-chip ${chip.tone}`}>
                                      {chip.label}
                                    </span>
                                  );
                                })()}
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
                              {t("kuku.lanOnlyModeTitle")}
                            </div>
                            <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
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
                                void remoteApi
                                  .setAgentHostPreferences({ lanOnlyMode: next })
                                  .then(() => onRefreshAgentStatus());
                              }
                            }}
                          />
                        </label>

                        {!isMobile ? (
                          <>
                            <div
                              style={{
                                display: "flex",
                                flexDirection: "column",
                                gap: 6,
                                padding: "8px 10px",
                                borderRadius: 9,
                                background: "var(--bg-elevated)",
                                border: "1px solid var(--border-subtle)",
                              }}
                            >
                              <div style={{ minWidth: 0 }}>
                                <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                                  {t("kuku.guardBannerModeTitle")}
                                </div>
                                <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2 }}>
                                  {t("kuku.guardBannerModeDesc")}
                                </div>
                              </div>
                              <select
                                className="kr-input"
                                style={{ height: 32, fontSize: 12.5 }}
                                value={agentHostStatus.guard_banner_mode || "lan_silent"}
                                onChange={(e) => {
                                  const nextMode = e.target.value;
                                  if (onUpdateHostPreferences) {
                                    onUpdateHostPreferences({ guardBannerMode: nextMode });
                                  } else {
                                    void remoteApi
                                      .setAgentHostPreferences({ guardBannerMode: nextMode })
                                      .then(() => onRefreshAgentStatus());
                                  }
                                }}
                              >
                                <option value="lan_silent">
                                  {t("kuku.guardBannerModeLanSilent")}
                                </option>
                                <option value="always_show">
                                  {t("kuku.guardBannerModeAlwaysShow")}
                                </option>
                                <option value="always_silent">
                                  {t("kuku.guardBannerModeAlwaysSilent")}
                                </option>
                              </select>
                            </div>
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

                            {isMacDesktop && macPrelogin?.supported && (
                              <div
                                style={{
                                  marginTop: 6,
                                  paddingTop: 10,
                                  borderTop: "1px solid var(--border-subtle, rgba(255,255,255,0.08))",
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 8,
                                }}
                              >
                                <div
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    justifyContent: "space-between",
                                    gap: 8,
                                    flexWrap: "wrap",
                                  }}
                                >
                                  <span style={{ fontSize: 12.5, fontWeight: 700 }}>
                                    {t("kuku.macPreLoginTitle")}
                                  </span>
                                  <span
                                    className={`kr-status-pill ${macPrelogin.service_installed ? "online" : ""}`}
                                    style={{ fontSize: 10.5 }}
                                  >
                                    {macPrelogin.service_installed
                                      ? t("kuku.macPreLoginInstalled")
                                      : t("kuku.macPreLoginNotInstalled")}
                                  </span>
                                </div>
                                <div
                                  style={{
                                    fontSize: 11.5,
                                    color: "var(--text-muted)",
                                    lineHeight: 1.5,
                                  }}
                                >
                                  {t("kuku.macPreLoginDesc")}
                                </div>
                                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                                  <button
                                    type="button"
                                    className="kr-btn primary"
                                    disabled={macPreloginBusy}
                                    onClick={() => {
                                      setMacPreloginBusy(true);
                                      setMacPreloginMsg(null);
                                      void remoteApi
                                        .installMacosPreloginService()
                                        .then((st) => {
                                          setMacPrelogin(st);
                                          setMacPreloginMsg(t("kuku.macPreLoginSuccessToast"));
                                          onRefreshAgentStatus();
                                        })
                                        .catch((err: unknown) => {
                                          setMacPreloginMsg(String(err));
                                        })
                                        .finally(() => setMacPreloginBusy(false));
                                    }}
                                  >
                                    {t("kuku.macPreLoginInstallBtn")}
                                  </button>
                                  {macPrelogin.service_installed && (
                                    <button
                                      type="button"
                                      className="kr-btn"
                                      disabled={macPreloginBusy}
                                      onClick={() => {
                                        setMacPreloginBusy(true);
                                        setMacPreloginMsg(null);
                                        void remoteApi
                                          .uninstallMacosPreloginService()
                                          .then((st) => {
                                            setMacPrelogin(st);
                                            setMacPreloginMsg(t("kuku.macPreLoginRemovedToast"));
                                          })
                                          .catch((err: unknown) => {
                                            setMacPreloginMsg(String(err));
                                          })
                                          .finally(() => setMacPreloginBusy(false));
                                      }}
                                    >
                                      {t("kuku.macPreLoginRemoveBtn")}
                                    </button>
                                  )}
                                </div>

                                <div
                                  style={{
                                    marginTop: 4,
                                    padding: "8px 10px",
                                    borderRadius: 8,
                                    background: "rgba(99, 102, 241, 0.08)",
                                    border: "1px solid rgba(99, 102, 241, 0.22)",
                                    display: "flex",
                                    flexDirection: "column",
                                    gap: 6,
                                  }}
                                >
                                  <div style={{ fontSize: 12, fontWeight: 600 }}>
                                    {t("kuku.macFileVaultTitle")}
                                  </div>
                                  <div
                                    style={{
                                      fontSize: 11,
                                      color: "var(--text-secondary)",
                                      lineHeight: 1.5,
                                    }}
                                  >
                                    {macPrelogin.filevault_active
                                      ? t("kuku.macFileVaultActiveDesc")
                                      : t("kuku.macFileVaultOffDesc")}
                                  </div>
                                  {macPrelogin.filevault_active && (
                                    <div>
                                      <button
                                        type="button"
                                        className="kr-btn"
                                        onClick={() => {
                                          if (
                                            typeof window !== "undefined" &&
                                            !window.confirm(t("kuku.macFileVaultRestartConfirm"))
                                          ) {
                                            return;
                                          }
                                          void remoteApi
                                            .triggerMacosFilevaultAuthrestart()
                                            .catch((err: unknown) => {
                                              setMacPreloginMsg(String(err));
                                            });
                                        }}
                                      >
                                        {t("kuku.macFileVaultRestartBtn")}
                                      </button>
                                    </div>
                                  )}
                                </div>

                                {macPreloginMsg && (
                                  <div
                                    style={{
                                      fontSize: 11.5,
                                      color: "var(--accent-primary, #6366f1)",
                                      fontWeight: 500,
                                    }}
                                  >
                                    {macPreloginMsg}
                                  </div>
                                )}
                              </div>
                            )}

                            {isWinDesktop && winPrelogin?.supported && (
                              <div
                                style={{
                                  marginTop: 6,
                                  paddingTop: 10,
                                  borderTop: "1px solid var(--border-subtle, rgba(255,255,255,0.08))",
                                  display: "flex",
                                  flexDirection: "column",
                                  gap: 8,
                                }}
                              >
                                <div
                                  style={{
                                    display: "flex",
                                    alignItems: "center",
                                    justifyContent: "space-between",
                                    gap: 8,
                                    flexWrap: "wrap",
                                  }}
                                >
                                  <span style={{ fontSize: 12.5, fontWeight: 700 }}>
                                    {t("kuku.winPreLoginTitle")}
                                  </span>
                                  <span
                                    className={`kr-status-pill ${winPrelogin.service_installed ? "online" : ""}`}
                                    style={{ fontSize: 10.5 }}
                                  >
                                    {winPrelogin.service_installed
                                      ? t("kuku.winPreLoginInstalled")
                                      : t("kuku.winPreLoginNotInstalled")}
                                  </span>
                                </div>
                                <div
                                  style={{
                                    fontSize: 11.5,
                                    color: "var(--text-muted)",
                                    lineHeight: 1.5,
                                  }}
                                >
                                  {t("kuku.winPreLoginDesc")}
                                </div>
                                <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                                  <button
                                    type="button"
                                    className="kr-btn primary"
                                    disabled={winPreloginBusy}
                                    onClick={() => {
                                      setWinPreloginBusy(true);
                                      setWinPreloginMsg(null);
                                      void remoteApi
                                        .installWindowsPreloginService()
                                        .then((st) => {
                                          setWinPrelogin(st);
                                          setWinPreloginMsg(t("kuku.winPreLoginSuccessToast"));
                                          onRefreshAgentStatus();
                                        })
                                        .catch((err: unknown) => {
                                          setWinPreloginMsg(String(err));
                                        })
                                        .finally(() => setWinPreloginBusy(false));
                                    }}
                                  >
                                    {t("kuku.winPreLoginInstallBtn")}
                                  </button>
                                  {winPrelogin.service_installed && (
                                    <button
                                      type="button"
                                      className="kr-btn"
                                      disabled={winPreloginBusy}
                                      onClick={() => {
                                        setWinPreloginBusy(true);
                                        setWinPreloginMsg(null);
                                        void remoteApi
                                          .uninstallWindowsPreloginService()
                                          .then((st) => {
                                            setWinPrelogin(st);
                                            setWinPreloginMsg(t("kuku.winPreLoginRemovedToast"));
                                          })
                                          .catch((err: unknown) => {
                                            setWinPreloginMsg(String(err));
                                          })
                                          .finally(() => setWinPreloginBusy(false));
                                      }}
                                    >
                                      {t("kuku.winPreLoginRemoveBtn")}
                                    </button>
                                  )}
                                </div>
                                {winPrelogin.service_installed && (
                                  <div
                                    style={{
                                      fontSize: 11,
                                      color: "var(--text-secondary)",
                                      lineHeight: 1.45,
                                    }}
                                  >
                                    {t("kuku.winPreLoginSasNote")}
                                  </div>
                                )}
                                {winPreloginMsg && (
                                  <div
                                    style={{
                                      fontSize: 11.5,
                                      color: "var(--accent-primary, #6366f1)",
                                      fontWeight: 500,
                                    }}
                                  >
                                    {winPreloginMsg}
                                  </div>
                                )}
                              </div>
                            )}
                          </>
                        ) : (
                          !isDesktopPerms &&
                          !isIosMobile &&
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

              {!isMobile && mcpGateway && (
                <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                    <span style={{ fontSize: 14.5, fontWeight: 700 }}>
                      {t("mcpHost.gatewayCardTitle")}
                    </span>
                    {mcpGateway.running && (
                      <span className="kr-status-pill online">
                        {t("mcpHost.gatewayOnlineBadge", { count: mcpGateway.tool_count })}
                      </span>
                    )}
                  </div>
                  <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
                    {t("mcpHost.gatewayDesc")}
                  </div>
                  <div
                    style={{
                      padding: "6px 9px",
                      borderRadius: 7,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                      fontFamily: "ui-monospace, SFMono-Regular, monospace",
                      fontSize: 11.5,
                      color: "var(--text-secondary)",
                      wordBreak: "break-all",
                    }}
                  >
                    {mcpGateway.http_url}
                  </div>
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
                        {t("mcpHost.gatewayEnableTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("mcpHost.gatewayEnableDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={mcpGateway.running}
                      onChange={(e) => {
                        void remoteApi
                          .setMcpGatewayEnabled(e.target.checked)
                          .then((next) => setMcpGateway(next))
                          .catch(() => {});
                      }}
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
                        {t("mcpHost.gatewayAllowOperateTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("mcpHost.gatewayAllowOperateDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={mcpGateway.allow_agent_operate}
                      onChange={(e) => {
                        void remoteApi
                          .setMcpAllowOperate(e.target.checked)
                          .then((next) => setMcpGateway(next))
                          .catch(() => {});
                      }}
                    />
                  </label>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                      padding: "8px 10px",
                      borderRadius: 8,
                      border: mcpEmergencyPaused
                        ? "1px solid rgba(248, 113, 113, 0.55)"
                        : "1px solid var(--border-subtle)",
                      background: mcpEmergencyPaused
                        ? "rgba(239, 68, 68, 0.14)"
                        : "var(--bg-elevated)",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("mcpHost.humanPauseTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("mcpHost.humanPauseDesc")} (Ctrl+Alt+Shift+P)
                      </div>
                    </div>
                    <button
                      type="button"
                      className={mcpEmergencyPaused ? "kr-btn primary" : "kr-btn"}
                      style={
                        mcpEmergencyPaused
                          ? { background: "#dc2626", borderColor: "#ef4444", color: "#fff" }
                          : undefined
                      }
                      onClick={() => void handleToggleMcpHumanPause()}
                    >
                      {mcpEmergencyPaused
                        ? t("mcpHost.humanPauseResumeBtn")
                        : t("mcpHost.humanPauseBtn")}
                    </button>
                  </div>
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    <button
                      type="button"
                      className="kr-btn primary"
                      style={{ flex: 1 }}
                      onClick={() => {
                        void navigator.clipboard
                          ?.writeText(mcpGateway.stdio_config_json)
                          .then(() => {
                            setMcpCopiedNotice(true);
                            window.setTimeout(() => setMcpCopiedNotice(false), 2200);
                          })
                          .catch(() => {});
                      }}
                    >
                      {t("mcpHost.gatewayCopyStdio")}
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ flex: 1 }}
                      onClick={() => {
                        void navigator.clipboard
                          ?.writeText(mcpGateway.http_config_json)
                          .then(() => {
                            setMcpCopiedNotice(true);
                            window.setTimeout(() => setMcpCopiedNotice(false), 2200);
                          })
                          .catch(() => {});
                      }}
                    >
                      {t("mcpHost.gatewayCopyHttp")}
                    </button>
                  </div>
                  {mcpCopiedNotice && (
                    <div style={{ fontSize: 11.5, color: "var(--online-text)" }}>
                      {t("mcpHost.gatewayCopiedToast")}
                    </div>
                  )}
                  <div style={{ borderTop: "1px solid var(--border-subtle)", paddingTop: 8 }}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ fontSize: 12 }}
                        onClick={() => {
                          const next = !mcpAuditExpanded;
                          setMcpAuditExpanded(next);
                          if (next) void loadMcpAuditLogs();
                        }}
                      >
                        {mcpAuditExpanded
                          ? t("mcpHost.auditHideBtn")
                          : t("mcpHost.auditShowBtn")}
                      </button>
                      {mcpAuditExpanded && (
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ fontSize: 11.5 }}
                          disabled={mcpAuditLoading}
                          onClick={() => void loadMcpAuditLogs()}
                        >
                          {t("mcpHost.auditRefreshBtn")}
                        </button>
                      )}
                    </div>
                    {mcpAuditExpanded && (
                      <div
                        style={{
                          marginTop: 8,
                          maxHeight: 220,
                          overflowY: "auto",
                          padding: "8px 10px",
                          borderRadius: 8,
                          background: "var(--bg-elevated)",
                          border: "1px solid var(--border-subtle)",
                          fontFamily: "ui-monospace, SFMono-Regular, monospace",
                          fontSize: 11,
                          display: "flex",
                          flexDirection: "column",
                          gap: 5,
                        }}
                      >
                        {mcpAuditEntries.length === 0 ? (
                          <div style={{ color: "var(--text-muted)" }}>
                            {t("mcpHost.auditEmpty")}
                          </div>
                        ) : (
                          mcpAuditEntries.map((entry, idx) => (
                            <div
                              key={idx}
                              style={{
                                borderBottom: "1px solid var(--border-subtle)",
                                paddingBottom: 4,
                                wordBreak: "break-all",
                                color: "var(--text-secondary)",
                              }}
                            >
                              {JSON.stringify(entry)}
                            </div>
                          ))
                        )}
                      </div>
                    )}
                  </div>
                </div>
              )}
            </>
          )}

          {/* ================= 4. GENERAL & APPEARANCE ================= */}
          {activeMenu === "general" && (
            <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ fontSize: 14.5, fontWeight: 700 }}>{t("mobile.mePrefsSection")}</div>
              {onSaveDeviceName && (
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
                      placeholder={agentHostStatus?.host_name || t("kuku.deviceNamePlaceholder")}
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
                <span style={{ fontSize: 13, color: "var(--text-secondary)" }}>
                  {t("mobile.meLanguageLabel")}
                </span>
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
              {props.themePrefs && props.onChangeThemePrefs ? (
                <div
                  style={{
                    marginTop: 4,
                    paddingTop: 12,
                    borderTop: "1px solid var(--border-subtle)",
                  }}
                >
                  <ThemePaletteControls
                    t={t}
                    prefs={props.themePrefs}
                    onChangePrefs={props.onChangeThemePrefs}
                    showLayoutSwitch={!isMobile}
                  />
                </div>
              ) : (
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
                  <span style={{ fontSize: 13, color: "var(--text-secondary)" }}>
                    {t("mobile.meThemeLabel")}
                  </span>
                  <button
                    className="kr-btn"
                    style={{ minWidth: 110 }}
                    onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
                  >
                    {theme === "dark" ? t("app.themeLight") : t("app.themeDark")}
                  </button>
                </div>
              )}
              <div
                style={{
                  marginTop: 4,
                  paddingTop: 12,
                  borderTop: "1px solid var(--border-subtle)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  flexWrap: "wrap",
                }}
              >
                <div style={{ minWidth: 0, flex: 1 }}>
                  <div style={{ fontSize: 13, fontWeight: 700 }}>
                    {t("kuku.dynNetTitle")}
                  </div>
                  <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 3 }}>
                    {dynNetProfile
                      ? t("kuku.dynNetDescActive", {
                          rev: dynNetProfile.revision,
                          label: dynNetProfile.profile_label,
                          lanMbps: Math.round(dynNetProfile.lan_auto_bitrate_kbps / 1000),
                          wanMbps: (dynNetProfile.wan_p2p_auto_bitrate_kbps / 1000).toFixed(1),
                        })
                      : t("kuku.dynNetDescFallback")}
                  </div>
                </div>
                  <button
                    type="button"
                    className="kr-btn primary"
                    disabled={syncingNetProfile}
                    onClick={() => void handleSyncDynamicNetworkProfile()}
                  >
                    {syncingNetProfile ? t("kuku.dynNetSyncingBtn") : t("kuku.dynNetSyncBtn")}
                  </button>
                </div>

                <div
                  style={{
                    marginTop: 4,
                    paddingTop: 14,
                    borderTop: "1px solid var(--border-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 11,
                  }}
                >
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                      {t("stage.sessionBgPrefsTitle")}
                    </div>
                    <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                      {t("stage.sessionBgPrefsDesc")}
                    </div>
                  </div>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("stage.prefKeepConnOnExitTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                        {t("stage.prefKeepConnOnExitDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={stagePrefs.keepConnectionOnStageExit}
                      onChange={(e) =>
                        updateStagePrefs({ keepConnectionOnStageExit: e.target.checked })
                      }
                    />
                  </label>

                  {isMobile && !isWebControllerRuntime() && (
                    <label
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 12,
                        cursor: "pointer",
                      }}
                    >
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                          {t("stage.prefMobileAutoPipTitle")}
                        </div>
                        <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                          {t("stage.prefMobileAutoPipDesc")}
                        </div>
                      </div>
                      <input
                        type="checkbox"
                        checked={stagePrefs.mobileAutoPipOnBackground}
                        onChange={(e) =>
                          updateStagePrefs({ mobileAutoPipOnBackground: e.target.checked })
                        }
                      />
                    </label>
                  )}

                  {isMobile && (() => {
                    const currentOrientMode: MobileStageOrientationMode =
                      stagePrefs.mobileDefaultOrientation ?? "auto_landscape";
                    const orientOptions: Array<{
                      mode: MobileStageOrientationMode;
                      label: string;
                    }> = [
                      { mode: "auto_landscape", label: t("kuku.mobileDefaultOrientAuto") },
                      { mode: "always_landscape", label: t("kuku.mobileDefaultOrientLandscape") },
                      { mode: "keep_portrait", label: t("kuku.mobileDefaultOrientPortrait") },
                    ];
                    return (
                      <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
                        <div>
                          <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                            {t("kuku.mobileDefaultOrientTitle")}
                          </div>
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--text-muted)",
                              marginTop: 2,
                              lineHeight: 1.45,
                            }}
                          >
                            {t("kuku.mobileDefaultOrientDesc")}
                          </div>
                        </div>
                        <div
                          role="group"
                          aria-label={t("kuku.mobileDefaultOrientTitle")}
                          style={{
                            display: "flex",
                            gap: 6,
                            background: "var(--bg-subbox)",
                            padding: 3,
                            borderRadius: 8,
                            border: "1px solid var(--border-subtle)",
                          }}
                        >
                          {orientOptions.map((opt) => {
                            const active = currentOrientMode === opt.mode;
                            return (
                              <button
                                key={opt.mode}
                                type="button"
                                aria-pressed={active}
                                onClick={() => {
                                  triggerHapticSafe("light");
                                  updateStagePrefs({
                                    mobileDefaultOrientation: opt.mode,
                                  });
                                }}
                                style={{
                                  flex: "1 0 0px",
                                  minWidth: 0,
                                  height: 30,
                                  borderRadius: 6,
                                  border: active
                                    ? "1px solid var(--border-subtle)"
                                    : "1px solid transparent",
                                  background: active ? "var(--bg-surface)" : "transparent",
                                  color: active ? "var(--text-strong)" : "var(--text-secondary)",
                                  fontSize: 12,
                                  fontWeight: active ? 600 : 500,
                                  cursor: "pointer",
                                  boxShadow: active ? "var(--shadow-sm)" : "none",
                                  whiteSpace: "nowrap",
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  padding: "0 6px",
                                }}
                              >
                                {opt.label}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    );
                  })()}

                  {(() => {
                    const currentImeBarMode =
                      (
                        stagePrefs as {
                          mobileImeShortcutBarMode?: "always" | "landscape_auto" | "never";
                        }
                      ).mobileImeShortcutBarMode ?? "landscape_auto";
                    const imeBarOptions: Array<{
                      mode: "always" | "landscape_auto" | "never";
                      label: string;
                    }> = [
                      { mode: "always", label: t("kuku.imeShortcutBarAlways") },
                      { mode: "landscape_auto", label: t("kuku.imeShortcutBarLandscapeAuto") },
                      { mode: "never", label: t("kuku.imeShortcutBarNever") },
                    ];
                    return (
                      <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
                        <div>
                          <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                            {t("kuku.imeShortcutBarTitle")}
                          </div>
                          <div
                            style={{
                              fontSize: 11,
                              color: "var(--text-muted)",
                              marginTop: 2,
                              lineHeight: 1.45,
                            }}
                          >
                            {t("kuku.imeShortcutBarDesc")}
                          </div>
                        </div>
                        <div
                          role="group"
                          aria-label={t("kuku.imeShortcutBarTitle")}
                          style={{
                            display: "flex",
                            gap: 6,
                            background: "var(--bg-subbox)",
                            padding: 3,
                            borderRadius: 8,
                            border: "1px solid var(--border-subtle)",
                          }}
                        >
                          {imeBarOptions.map((opt) => {
                            const active = currentImeBarMode === opt.mode;
                            return (
                              <button
                                key={opt.mode}
                                type="button"
                                aria-pressed={active}
                                onClick={() => {
                                  triggerHapticSafe("light");
                                  updateStagePrefs({
                                    mobileImeShortcutBarMode: opt.mode,
                                  } as Partial<StageShortcutPreferences>);
                                }}
                                style={{
                                  flex: "1 0 0px",
                                  minWidth: 0,
                                  height: 30,
                                  borderRadius: 6,
                                  border: active
                                    ? "1px solid var(--border-subtle)"
                                    : "1px solid transparent",
                                  background: active ? "var(--bg-surface)" : "transparent",
                                  color: active ? "var(--text-strong)" : "var(--text-secondary)",
                                  fontSize: 12,
                                  fontWeight: active ? 600 : 500,
                                  cursor: "pointer",
                                  boxShadow: active ? "var(--shadow-sm)" : "none",
                                  whiteSpace: "nowrap",
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  padding: "0 6px",
                                }}
                              >
                                {opt.label}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    );
                  })()}
                </div>

                {!isMobile && (
                <div
                  style={{
                    marginTop: 4,
                    paddingTop: 14,
                    borderTop: "1px solid var(--border-subtle)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 11,
                  }}
                >
                  <div>
                    <div style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                      {t("stage.shortcutPrefsTitle")}
                    </div>
                    <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 2, lineHeight: 1.45 }}>
                      {t("stage.shortcutPrefsDesc")}
                    </div>
                  </div>

                  {!isWebControllerRuntime() && (
                    <label
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 12,
                        cursor: "pointer",
                      }}
                    >
                      <div style={{ minWidth: 0 }}>
                        <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                          {t("stage.prefSystemKeyGrabTitle")}
                        </div>
                        <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                          {t("stage.prefSystemKeyGrabDesc")}
                        </div>
                      </div>
                      <input
                        type="checkbox"
                        checked={stagePrefs.captureSystemShortcuts}
                        onChange={(e) =>
                          updateStagePrefs({ captureSystemShortcuts: e.target.checked })
                        }
                      />
                    </label>
                  )}

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("stage.prefTrackpadPassthroughTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("stage.prefTrackpadPassthroughDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={stagePrefs.trackpadGesturePassthrough}
                      onChange={(e) =>
                        updateStagePrefs({ trackpadGesturePassthrough: e.target.checked })
                      }
                    />
                  </label>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("stage.prefDoubleTapCtrlTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("stage.prefDoubleTapCtrlDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={stagePrefs.doubleTapCtrlUnlock}
                      onChange={(e) => updateStagePrefs({ doubleTapCtrlUnlock: e.target.checked })}
                    />
                  </label>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("stage.prefDoubleTapEscTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("stage.prefDoubleTapEscDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={stagePrefs.doubleTapEscExit}
                      onChange={(e) => updateStagePrefs({ doubleTapEscExit: e.target.checked })}
                    />
                  </label>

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
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                      <span style={{ fontSize: 12, fontWeight: 600 }}>
                        {t("stage.prefDoubleTapIntervalLabel")}
                      </span>
                      <span style={{ fontSize: 11.5, fontVariantNumeric: "tabular-nums", color: "var(--accent-text)", fontWeight: 700 }}>
                        {stagePrefs.doubleTapIntervalMs} ms
                      </span>
                    </div>
                    <input
                      type="range"
                      min={200}
                      max={500}
                      step={10}
                      value={stagePrefs.doubleTapIntervalMs}
                      onChange={(e) =>
                        updateStagePrefs({
                          doubleTapIntervalMs: Number(e.target.value),
                          customIntervalAdjusted: true,
                        })
                      }
                      style={{ width: "100%", accentColor: "var(--accent)" }}
                    />
                  </div>

                  <label
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      cursor: "pointer",
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600 }}>
                        {t("stage.prefSpaceHandPanTitle")}
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {t("stage.prefSpaceHandPanDesc")}
                      </div>
                    </div>
                    <input
                      type="checkbox"
                      checked={stagePrefs.spacebarHandPan}
                      onChange={(e) => updateStagePrefs({ spacebarHandPan: e.target.checked })}
                    />
                  </label>
                </div>
              )}
              <WebLocalStateCard t={t} onAfterWipe={onSignOut} />
            </div>
          )}

          {/* ================= 1B. OFFICIAL ANNOUNCEMENTS CENTER ================= */}
          {activeMenu === "announcements" && (
            <OfficialAnnouncementsPanel language={language} t={t} />
          )}

          {/* ================= 5. ABOUT, CHANGELOG & USER FEEDBACK ================= */}
          {activeMenu === "about" && (
            <>
              <AppUpdateCard
                currentVersion={flavorInfo?.app_version ?? "0.1.8.0015"}
                language={language}
                t={t}
                hasActiveRemoteSession={Boolean(hosts?.some((h) => h.connected))}
              />

              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                    flexWrap: "wrap",
                  }}
                >
                  <div>
                    <div style={{ fontSize: 16, fontWeight: 700 }}>{t("app.brand")}</div>
                    <div style={{ fontSize: 12.5, color: "var(--text-secondary)", marginTop: 4 }}>
                      {t("app.aboutCurrentVersion", {
                        version: flavorInfo?.app_version ?? "0.1.8.0010",
                      })}{" "}
                      · {t("app.aboutPlatformBadge", { platform: flavorInfo?.os_platform ?? "native" })}
                    </div>
                    <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 8 }}>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 26, minHeight: 26, padding: "0 10px", fontSize: 11.5 }}
                        onClick={() => void remoteApi.openExternalUrl("https://github.com/kukuvm/kuku-remote")}
                      >
                        GitHub · kuku-remote (AGPL-3.0) ↗
                      </button>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 26, minHeight: 26, padding: "0 10px", fontSize: 11.5 }}
                        onClick={() => void remoteApi.openExternalUrl("https://github.com/kukuvm/kuku-relay")}
                      >
                        GitHub · kuku-relay (MIT) ↗
                      </button>
                    </div>
                  </div>
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    <button
                      type="button"
                      className="kr-btn primary"
                      onClick={() => onOpenAboutFeedback?.("feedback")}
                    >
                      {t("app.aboutFeedbackEntryBtn")}
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      onClick={() => onOpenAboutFeedback?.("history")}
                    >
                      {t("app.aboutTabHistory", { count: "..." }).replace(" (...)", "")}
                    </button>
                  </div>
                </div>
              </div>

              <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div style={{ fontSize: 14, fontWeight: 700 }}>{t("app.aboutChangelogHeading")}</div>
                {changelogPreview.map((cl) => (
                  <div
                    key={cl.version}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 9,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                      <span style={{ fontSize: 13, fontWeight: 700 }}>
                        v{cl.version} · {cl.title}
                      </span>
                      <span style={{ fontSize: 11, color: "var(--text-muted)" }}>{cl.date}</span>
                    </div>
                    <ul
                      style={{
                        margin: "6px 0 0",
                        paddingLeft: 18,
                        fontSize: 12,
                        color: "var(--text-secondary)",
                        lineHeight: 1.6,
                      }}
                    >
                      {cl.items.map((line, idx) => (
                        <li key={idx}>{line}</li>
                      ))}
                    </ul>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>
      </div>

      <AddSelfHostedRelayModal
        open={addSelfHostedModalOpen}
        onClose={() => setAddSelfHostedModalOpen(false)}
        t={t}
        language={language}
        onShowToast={onShowToast}
        onSubmit={async (params) => {
          if (onAddSelfHostedRelay) {
            await onAddSelfHostedRelay(params);
            return;
          }
          const next = await remoteApi.addSelfHostedRelay(
            params.name,
            params.wsUrl,
            params.accessToken,
            params.serverPubkeyHex,
            params.linkMode
          );
          if (next.length > 0) {
            setSelectedSelfHostedId(next[next.length - 1].id);
          }
          onRefreshAgentStatus();
          onShowToast?.(t("relayDeploy.addedNodeToast"));
        }}
      />
    </div>
  );
}
