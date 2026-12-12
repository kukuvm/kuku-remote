import { useEffect, useRef, useState } from "react";
import { capturePointerSafe, isWebControllerRuntime, remoteApi } from "../api/remote";
import type {
  BuiltinKeymapSummary,
  ConnectedHostView,
  KeymapProfile,
  PipelineDiagnostics,
  RemoteDisplayModesView,
  RemoteHostUpdateStatus,
  RemoteTargetSummary,
  StreamQualityPreset,
} from "../types/remote";
import type { DesktopTouchMode } from "../utils/kukuDesktopInput";
import { localizeRemoteError } from "../utils/errorLocalizer";
import {
  formatCleanPeerAddr,
  isHostDirectWanP2p,
  isHostOnLan,
  resolveStageTransportBadge,
} from "../utils/lanTransport";
import {
  computeMatchedSecondDisplayResolution,
  shouldAutoEnableHiDpi,
} from "./WirelessSecondDisplayModal";
import type {
  DisplayResolutionRequestSpec,
  SavedDisplayResolutionPolicy,
} from "../utils/displayResolutionPolicy";
import {
  formatRemoteHostOtaBytes,
  getRemoteHostOtaStageLabel,
  getRemoteHostOtaTierLabel,
  hasRemoteHostOtaUpdate,
  isRemoteHostOtaActive,
  isRemoteHostOtaDone,
  isRemoteHostOtaError,
} from "../utils/remoteHostOta";
import {
  loadStageShortcutPreferences,
  saveStageShortcutPreferences,
  STAGE_PREFS_STORAGE_KEY,
  STAGE_PREFS_SYNC_EVENT,
  type MobileStageOrientationMode,
  type StageShortcutPreferences,
} from "../utils/stageViewportPreferences";

export type ControlCenterPage =
  | "main"
  | "display"
  | "security"
  | "peripherals"
  | "more"
  | "network"
  | "shortcuts"
  | "host_ota";

interface MobileControlCenterProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  open: boolean;
  onClose: () => void;
  activeHost: ConnectedHostView;
  activeTarget: RemoteTargetSummary;
  isDesktopTarget: boolean;
  isMacTarget: boolean;
  switchableTargets: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }>;
  onSelectTarget: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onRefreshHosts?: () => Promise<void> | void;
  onShowToast?: (msg: string) => void;
  streamStats: { fps: number; w: number; h: number };
  sessionTrafficBytes: number;
  liveRttMs: number;
  udpFastActive?: boolean;
  activeCodecLabel?: string;
  liveSpeedKbps?: number;
  autoEquilibriumTier?: number;
  pipelineDiag?: PipelineDiagnostics;
  targetFps: number;
  fpsAuto?: boolean;
  onChangeTargetFps: (fps: number | null) => void;
  qualityPreset: StreamQualityPreset;
  customBitrateMbps: number | null;
  onApplyStreamQuality: (preset: StreamQualityPreset, customMbps: number | null) => void;
  mobileNative1To1Zoom?: number;
  isMobileNative1To1?: boolean;
  onToggleMobileNative1To1?: () => void;
  mobileMatchedScreenLabel?: string;
  onMatchMobileScreenResolution?: () => Promise<void> | void;
  desktopTouchMode: DesktopTouchMode;
  onChangeDesktopTouchMode: (mode: DesktopTouchMode) => void;
  touchVirtualMouseEnabled?: boolean;
  onToggleTouchVirtualMouse?: () => void;
  floatingMouseVisible: boolean;
  onToggleFloatingMouse: () => void;
  pointerSpeed: number;
  onChangePointerSpeed: (v: number) => void;
  autoHideCursor: boolean;
  onToggleAutoHideCursor: () => void;
  smartMacWinMap: boolean;
  onToggleSmartMacWinMap: () => void;
  gamepadConnected: boolean;
  viewOnlyMode: boolean;
  onToggleViewOnlyMode: () => void;
  landscapeRotated: boolean;
  onToggleRotateScreen: () => void;
  remoteAudioEnabled?: boolean;
  onToggleRemoteAudio?: () => void;
  hostMuted: boolean;
  onToggleHostMuted: () => void;
  restoreSoundOnExit: boolean;
  onToggleRestoreSoundOnExit: () => void;
  blackoutEnabled: boolean;
  onToggleBlackout: () => void;
  lockHostOnExit: boolean;
  onToggleLockHostOnExit: () => void;
  autoUnlockEnabled: boolean;
  autoUnlockPassword: string;
  onChangeAutoUnlock: (enabled: boolean, password: string) => void;
  onTriggerAutoUnlockNow: () => void;
  micEnabled: boolean;
  onToggleMic: () => void;
  showMicInQuickBar: boolean;
  onToggleShowMicInQuickBar: () => void;
  autoHideToolbar: boolean;
  onToggleAutoHideToolbar: () => void;
  showHudStats?: boolean;
  onToggleShowHudStats?: () => void;
  edgeShortcutsVisible: boolean;
  onToggleEdgeShortcuts: () => void;
  forceSafeRelay: boolean;
  onToggleForceSafeRelay: () => void;
  presets: BuiltinKeymapSummary[];
  activeKeymap: KeymapProfile | null;
  onToggleKeymapMaster: () => void;
  onSelectPreset: (p: BuiltinKeymapSummary) => void;
  autoClipboard: boolean;
  onToggleAutoClipboard?: () => void;
  onPushClipboard: () => void;
  onPullClipboard: () => void;
  onPasteLocalBundleToRemote?: () => void;
  hostCursorHidden?: boolean;
  onToggleHostCursorHidden?: () => void;
  hiDpiOverride?: boolean;
  onChangeHiDpiOverride?: (enabled: boolean) => void;
  savedDisplayResPolicy?: SavedDisplayResolutionPolicy | null;
  displayModesRefreshNonce?: number;
  onRequestDisplayResolution?: (spec: DisplayResolutionRequestSpec) => void;
  onClearDisplayResolutionPolicy?: () => void;
  onTrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  onUntrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  onSendKeyCombo?: (combo: string) => void;
  onSendNav: (
    nav: "back" | "home" | "recents" | "vol_up" | "vol_down" | "rotate" | "wake" | "lock"
  ) => void;
  onResetViewport?: () => void;
  onToggleFullscreen: () => void;
  onEnterMiniWindow: () => void;
  onOpenFileTransfer: () => void;
  onOpenGestureGuide: () => void;
  onExitKeepBackground: () => void;
  onDisconnectSession: () => void;
  remoteHostUpdateStatus?: RemoteHostUpdateStatus | null;
  onUpdateRemoteHostUpdateStatus?: (status: RemoteHostUpdateStatus) => void;
}

function ToggleSwitch({ checked, onChange }: { checked: boolean; onChange: () => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      className={`kr-kuku-switch ${checked ? "on" : ""}`}
      onClick={onChange}
    >
      <span className="kr-kuku-switch-knob" />
    </button>
  );
}

function InteractiveRangeSlider({
  value,
  min,
  max,
  step,
  onCommit,
}: {
  value: number;
  min: number;
  max: number;
  step: number;
  onCommit: (next: number) => void;
}) {
  const [draft, setDraft] = useState<number>(value);
  const draggingRef = useRef(false);
  const trackRef = useRef<HTMLDivElement | null>(null);
  const lastEmitAtRef = useRef(0);

  useEffect(() => {
    if (!draggingRef.current) {
      setDraft(value);
    }
  }, [value]);

  const snapValue = (raw: number) => {
    const clamped = Math.min(max, Math.max(min, raw));
    const snapped = Math.round((clamped - min) / step) * step + min;
    const inv = Math.round(1 / step) || 20;
    return Math.min(max, Math.max(min, Math.round(snapped * inv) / inv));
  };

  const computeFromClient = (clientX: number, clientY: number) => {
    const el = trackRef.current;
    if (!el) return draft;
    const rect = el.getBoundingClientRect();
    const isRotatedVertical = rect.height > rect.width * 1.4;
    const ratio = isRotatedVertical
      ? (clientY - rect.top) / Math.max(1, rect.height)
      : (clientX - rect.left) / Math.max(1, rect.width);
    return snapValue(min + Math.min(1, Math.max(0, ratio)) * (max - min));
  };

  const pct = Math.min(100, Math.max(0, ((draft - min) / Math.max(0.0001, max - min)) * 100));

  const stepBy = (delta: number) => {
    const next = snapValue(draft + delta);
    setDraft(next);
    onCommit(next);
  };

  return (
    <div
      className="kr-kuku-floating-ctl"
      style={{ display: "flex", alignItems: "center", gap: 8, width: "100%", userSelect: "none" }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        className="kr-btn"
        style={{ width: 28, minWidth: 28, height: 28, minHeight: 28, padding: 0, fontSize: 15, fontWeight: 700 }}
        onClick={() => stepBy(-step * 2)}
      >
        −
      </button>
      <div
        ref={trackRef}
        role="slider"
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={draft}
        style={{
          flex: 1,
          height: 32,
          display: "flex",
          alignItems: "center",
          position: "relative",
          cursor: "pointer",
          touchAction: "none",
        }}
        onPointerDown={(e) => {
          e.stopPropagation();
          e.preventDefault();
          draggingRef.current = true;
          capturePointerSafe(e.currentTarget, e.pointerId);
          const next = computeFromClient(e.clientX, e.clientY);
          setDraft(next);
          lastEmitAtRef.current = Date.now();
          onCommit(next);
        }}
        onPointerMove={(e) => {
          if (!draggingRef.current) return;
          e.stopPropagation();
          const next = computeFromClient(e.clientX, e.clientY);
          setDraft(next);
          const now = Date.now();
          if (now - lastEmitAtRef.current >= 90) {
            lastEmitAtRef.current = now;
            onCommit(next);
          }
        }}
        onPointerUp={(e) => {
          if (!draggingRef.current) return;
          e.stopPropagation();
          draggingRef.current = false;
          const next = computeFromClient(e.clientX, e.clientY);
          setDraft(next);
          onCommit(next);
        }}
        onPointerCancel={(e) => {
          if (!draggingRef.current) return;
          e.stopPropagation();
          draggingRef.current = false;
          onCommit(draft);
        }}
      >
        <div
          style={{
            width: "100%",
            height: 6,
            borderRadius: 999,
            background: "rgba(255, 255, 255, 0.16)",
            position: "relative",
            overflow: "hidden",
          }}
        >
          <div
            style={{
              width: `${pct}%`,
              height: "100%",
              borderRadius: 999,
              background: "var(--accent-btn-grad, #2563eb)",
            }}
          />
        </div>
        <div
          style={{
            position: "absolute",
            left: `${pct}%`,
            top: "50%",
            width: 18,
            height: 18,
            borderRadius: 999,
            background: "#ffffff",
            border: "2.5px solid var(--accent, #2563eb)",
            boxShadow: "0 2px 8px rgba(0,0,0,0.45)",
            transform: "translate(-50%, -50%)",
            pointerEvents: "none",
          }}
        />
      </div>
      <button
        type="button"
        className="kr-btn"
        style={{ width: 28, minWidth: 28, height: 28, minHeight: 28, padding: 0, fontSize: 15, fontWeight: 700 }}
        onClick={() => stepBy(step * 2)}
      >
        +
      </button>
    </div>
  );
}

export function MobileControlCenter(props: MobileControlCenterProps) {
  const {
    t,
    open,
    onClose,
    activeHost,
    activeTarget,
    isDesktopTarget,
    isMacTarget,
    switchableTargets,
    onSelectTarget,
    onRefreshHosts,
    onShowToast,
    streamStats,
    sessionTrafficBytes,
    liveRttMs,
    udpFastActive = false,
    activeCodecLabel = "HEVC / H.264",
    liveSpeedKbps = 0,
    autoEquilibriumTier = 1,
    pipelineDiag,
    targetFps,
    fpsAuto = true,
    onChangeTargetFps,
    qualityPreset,
    customBitrateMbps,
    onApplyStreamQuality,
    mobileNative1To1Zoom = 1,
    isMobileNative1To1 = false,
    onToggleMobileNative1To1,
    mobileMatchedScreenLabel,
    onMatchMobileScreenResolution,
    desktopTouchMode,
    onChangeDesktopTouchMode,
    touchVirtualMouseEnabled = true,
    onToggleTouchVirtualMouse,
    floatingMouseVisible,
    onToggleFloatingMouse,
    pointerSpeed,
    onChangePointerSpeed,
    autoHideCursor,
    onToggleAutoHideCursor,
    smartMacWinMap,
    onToggleSmartMacWinMap,
    gamepadConnected,
    viewOnlyMode,
    onToggleViewOnlyMode,
    landscapeRotated,
    onToggleRotateScreen,
    remoteAudioEnabled = true,
    onToggleRemoteAudio,
    hostMuted,
    onToggleHostMuted,
    restoreSoundOnExit,
    onToggleRestoreSoundOnExit,
    blackoutEnabled,
    onToggleBlackout,
    lockHostOnExit,
    onToggleLockHostOnExit,
    autoUnlockEnabled,
    autoUnlockPassword,
    onChangeAutoUnlock,
    onTriggerAutoUnlockNow,
    micEnabled,
    onToggleMic,
    showMicInQuickBar,
    onToggleShowMicInQuickBar,
    autoHideToolbar,
    onToggleAutoHideToolbar,
    showHudStats = false,
    onToggleShowHudStats,
    edgeShortcutsVisible,
    onToggleEdgeShortcuts,
    forceSafeRelay: _forceSafeRelay,
    onToggleForceSafeRelay: _onToggleForceSafeRelay,
    presets,
    activeKeymap,
    onToggleKeymapMaster,
    onSelectPreset,
    autoClipboard,
    onToggleAutoClipboard,
    onPushClipboard,
    onPullClipboard,
    onPasteLocalBundleToRemote,
    hostCursorHidden = false,
    onToggleHostCursorHidden,
    hiDpiOverride,
    onChangeHiDpiOverride,
    savedDisplayResPolicy = null,
    displayModesRefreshNonce = 0,
    onRequestDisplayResolution,
    onClearDisplayResolutionPolicy,
    onTrackVirtualDisplay,
    onUntrackVirtualDisplay,
    onSendKeyCombo,
    onSendNav,
    onResetViewport,
    onToggleFullscreen,
    onEnterMiniWindow,
    onOpenFileTransfer,
    onOpenGestureGuide,
    onExitKeepBackground,
    onDisconnectSession,
    remoteHostUpdateStatus = null,
    onUpdateRemoteHostUpdateStatus,
  } = props;

  const [page, setPage] = useState<ControlCenterPage>("main");
  const [checkingHostOta, setCheckingHostOta] = useState(false);
  const [triggeringHostOta, setTriggeringHostOta] = useState(false);
  const [qualityTab, setQualityTab] = useState<"preset" | "custom">(
    customBitrateMbps != null ? "custom" : "preset"
  );
  const [displayModesInfo, setDisplayModesInfo] = useState<RemoteDisplayModesView | null>(null);
  const [switchingDisplayRes, setSwitchingDisplayRes] = useState(false);
  const [virtualDispBusy, setVirtualDispBusy] = useState(false);
  const [virtualDispHiDpi, setVirtualDispHiDpi] = useState<boolean>(() =>
    shouldAutoEnableHiDpi(isMacTarget)
  );
  const [virtualDispHiDpiTouched, setVirtualDispHiDpiTouched] = useState(false);
  const [stagePrefs, setStagePrefs] = useState<StageShortcutPreferences>(() =>
    loadStageShortcutPreferences()
  );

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

  useEffect(() => {
    if (!virtualDispHiDpiTouched) {
      setVirtualDispHiDpi(shouldAutoEnableHiDpi(isMacTarget));
    }
  }, [isMacTarget, virtualDispHiDpiTouched]);

  useEffect(() => {
    if (!open || page !== "display" || !isDesktopTarget || !activeHost?.connected || !activeTarget) {
      return;
    }
    let cancelled = false;
    void remoteApi
      .listRemoteDisplayModes(activeHost.host_id, activeTarget.id)
      .then((info) => {
        if (!cancelled) setDisplayModesInfo(info);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [
    open,
    page,
    isDesktopTarget,
    activeHost?.host_id,
    activeHost?.connected,
    activeTarget?.id,
    displayModesRefreshNonce,
  ]);

  if (!open) return null;

  const trafficMb = sessionTrafficBytes / (1024 * 1024);
  const privacyProtected = blackoutEnabled || hostMuted || lockHostOnExit;
  const isDirectTransport =
    udpFastActive || activeHost.transport_kind === "direct_p2p";
  const defaultCustomMbps = isDirectTransport
    ? 15
    : activeHost.transport_kind === "self_hosted_relay"
    ? 8
    : 4;
  const resolveMobileCustomBitratePreset = (
    val: number,
    curPreset: StreamQualityPreset
  ): StreamQualityPreset => {
    if (curPreset === "original" || val >= 32) return "original";
    if (curPreset === "p4k" || curPreset === "ultra" || val >= 24) return "p4k";
    if (curPreset === "p2k" || val > 12) return "p2k";
    if (val > 5) return "p1080";
    return "p720";
  };
  const autoTierMbpsMap = isDirectTransport
    ? [24.0, 14.0, 8.0, 5.0, 3.5, 2.5]
    : [10.0, 6.0, 4.5, 3.5, 2.5, 2.0];
  const effectiveMbps =
    customBitrateMbps != null
      ? customBitrateMbps
      : qualityPreset === "original"
      ? isDirectTransport
        ? 45.0
        : 32.0
      : qualityPreset === "p4k" || qualityPreset === "ultra"
      ? isDirectTransport
        ? 32.0
        : 24.0
      : qualityPreset === "p2k"
      ? isDirectTransport
        ? 20.0
        : 15.0
      : qualityPreset === "p1080" || qualityPreset === "balanced"
      ? isDirectTransport
        ? 12.0
        : 8.0
      : qualityPreset === "p720" ||
        qualityPreset === "smooth" ||
        qualityPreset === "low" ||
        qualityPreset === "ultra_low"
      ? isDirectTransport
        ? 6.0
        : 4.5
      : autoTierMbpsMap[Math.min(5, Math.max(0, autoEquilibriumTier))] ??
        (isDirectTransport ? 15.0 : 6.0);
  const fpsOptions = [30, 60, 90, 120, 144] as const;
  const highlightedFps = fpsOptions.reduce((best, cur) =>
    Math.abs(cur - targetFps) < Math.abs(best - targetFps) ? cur : best
  );
  const estMbPerMin = (effectiveMbps * 7.5).toFixed(effectiveMbps < 1 ? 1 : 0);
  const rttDisplay = liveRttMs > 0 ? liveRttMs : activeHost.rtt_ms || 12;
  const transportBadge = resolveStageTransportBadge(t, activeHost, udpFastActive);
  const qualitySummary =
    customBitrateMbps != null
      ? `${customBitrateMbps}M`
      : qualityPreset === "original"
      ? t("kuku.qOriginal")
      : qualityPreset === "p4k" || qualityPreset === "ultra"
      ? "4K"
      : qualityPreset === "p2k"
      ? "2K"
      : qualityPreset === "p1080" || qualityPreset === "balanced"
      ? "1080P"
      : qualityPreset === "p720" ||
        qualityPreset === "smooth" ||
        qualityPreset === "low" ||
        qualityPreset === "ultra_low"
      ? "720P"
      : t("kuku.qAuto");

  const renderBackHeader = (title: string, backTo: ControlCenterPage = "main") => (
    <div className="kr-kuku-subhead">
      <button
        type="button"
        className="kr-kuku-back-btn"
        onClick={() => setPage(backTo)}
      >
        ‹
      </button>
      <span className="kr-kuku-subhead-title">{title}</span>
      <button
        type="button"
        className="kr-kuku-back-btn"
        onClick={onClose}
      >
        ✕
      </button>
    </div>
  );

  return (
    <div
      className="kr-kuku-sheet-backdrop kr-kuku-floating-ctl"
      onPointerDown={(e) => e.stopPropagation()}
      onWheel={(e) => e.stopPropagation()}
      onClick={() => {
        setPage("main");
        onClose();
      }}
    >
      <div
        className="kr-kuku-sheet kr-kuku-floating-ctl"
        onPointerDown={(e) => e.stopPropagation()}
        onWheel={(e) => e.stopPropagation()}
        onClick={(e) => e.stopPropagation()}
      >
        {page === "main" && (
          <>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  fontSize: 12.5,
                  color: "rgba(228, 228, 231, 0.88)",
                }}
              >
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <span style={{ opacity: 0.78 }}>⇅</span>
                  <span>{t("kuku.trafficUsed")}</span>
                </span>
                <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                  <button
                    type="button"
                    onClick={() => setPage("network")}
                    title={transportBadge.tooltip}
                    className={`kr-pro-transport-chip on-dark ${transportBadge.tone}`}
                    style={{ cursor: "pointer" }}
                  >
                    {transportBadge.label}
                  </button>
                  <strong style={{ fontVariantNumeric: "tabular-nums", color: "#fff" }}>
                    {trafficMb.toFixed(2)} MB
                  </strong>
                </span>
              </div>

              <button
                type="button"
                onClick={() => setPage("security")}
                style={{
                  alignSelf: "flex-start",
                  background: "transparent",
                  border: "none",
                  padding: "2px 0",
                  fontSize: 12.5,
                  fontWeight: 600,
                  color: privacyProtected ? "#34d399" : "#f59e0b",
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  cursor: "pointer",
                }}
              >
                <span>🛡</span>
                <span>{privacyProtected ? t("kuku.privacyOk") : t("kuku.privacyWarn")}</span>
              </button>
            </div>

            {!isDesktopTarget && (
              <div className="kr-android-mobile-quick-row">
                <button
                  type="button"
                  className="kr-android-mobile-quick-btn"
                  onClick={() => onSendNav("vol_up")}
                >
                  {t("stage.railVolUp")}
                </button>
                <button
                  type="button"
                  className="kr-android-mobile-quick-btn"
                  onClick={() => onSendNav("vol_down")}
                >
                  {t("stage.railVolDown")}
                </button>
                <button
                  type="button"
                  className="kr-android-mobile-quick-btn"
                  onClick={() => {
                    onSendKeyCombo?.("notifications");
                    onClose();
                  }}
                >
                  {t("stage.navNotifications")}
                </button>
                <button
                  type="button"
                  className="kr-android-mobile-quick-btn"
                  onClick={() => onSendNav("wake")}
                >
                  {t("stage.railWake")}
                </button>
                <button
                  type="button"
                  className="kr-android-mobile-quick-btn"
                  onClick={() => {
                    onSendNav("lock");
                    onClose();
                  }}
                >
                  {t("stage.railLock")}
                </button>
              </div>
            )}

            <div className="kr-kuku-quick-strip">
              <button
                type="button"
                className="kr-kuku-quick-tile"
                onClick={() => {
                  onClose();
                  onExitKeepBackground();
                }}
              >
                <span style={{ fontSize: 18 }}>⇥</span>
                <span>{t("kuku.exitKeepBg")}</span>
              </button>

              <button
                type="button"
                className={`kr-kuku-quick-tile ${landscapeRotated ? "active" : ""}`}
                onClick={onToggleRotateScreen}
              >
                <span style={{ fontSize: 18 }}>⟳</span>
                <span>{t("kuku.rotateScreen")}</span>
              </button>

              <button
                type="button"
                className={`kr-kuku-quick-tile ${remoteAudioEnabled ? "active" : ""}`}
                onClick={() => (onToggleRemoteAudio ?? onToggleHostMuted)()}
              >
                <span style={{ fontSize: 18 }}>{remoteAudioEnabled ? "🔊" : "🔇"}</span>
                <span>{remoteAudioEnabled ? t("kuku.soundOn") : t("kuku.soundMuted")}</span>
              </button>

              <button
                type="button"
                className={`kr-kuku-quick-tile ${viewOnlyMode ? "active" : ""}`}
                onClick={onToggleViewOnlyMode}
              >
                <span style={{ fontSize: 18 }}>👁</span>
                <span>{t("kuku.viewOnly")}</span>
              </button>

              <button
                type="button"
                className="kr-kuku-quick-tile"
                onClick={() => {
                  onClose();
                  onEnterMiniWindow();
                }}
              >
                <span style={{ fontSize: 18 }}>⧉</span>
                <span>{t("kuku.miniWindow")}</span>
              </button>

              <button
                type="button"
                className="kr-kuku-quick-tile"
                onClick={() => {
                  onResetViewport?.();
                  onToggleFullscreen();
                  onClose();
                }}
              >
                <span style={{ fontSize: 18 }}>⛶</span>
                <span>{t("kuku.fullscreenWin")}</span>
              </button>

              {onToggleMobileNative1To1 && (
                <button
                  type="button"
                  className={`kr-kuku-quick-tile ${isMobileNative1To1 ? "active" : ""}`}
                  onClick={() => {
                    onToggleMobileNative1To1();
                    onClose();
                  }}
                >
                  <span style={{ fontSize: 13.5, fontWeight: 800, letterSpacing: "-0.02em" }}>
                    1:1
                  </span>
                  <span>{t("kuku.mobileNative1To1Quick")}</span>
                </button>
              )}

              {showMicInQuickBar && (
                <button
                  type="button"
                  className={`kr-kuku-quick-tile ${micEnabled ? "active" : ""}`}
                  onClick={onToggleMic}
                >
                  <span style={{ fontSize: 18 }}>🎙</span>
                  <span>{t("kuku.microphone")}</span>
                </button>
              )}

              <button
                type="button"
                className="kr-kuku-quick-tile danger"
                onClick={() => {
                  onClose();
                  onDisconnectSession();
                }}
              >
                <span style={{ fontSize: 18 }}>✕</span>
                <span>{t("kuku.disconnectNow")}</span>
              </button>
            </div>

            <div style={{ fontSize: 12, fontWeight: 600, color: "rgba(212, 212, 216, 0.72)" }}>
              {t("kuku.sectionControls")}
            </div>

            <div className="kr-kuku-card-group">
              <div className="kr-kuku-row-item">
                <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                  <span className="kr-kuku-keycap-badge">A</span>
                  <span style={{ fontSize: 14, fontWeight: 600 }}>{t("kuku.enableKeymap")}</span>
                </div>
                <ToggleSwitch checked={Boolean(activeKeymap)} onChange={onToggleKeymapMaster} />
              </div>
              {activeKeymap && presets.length > 0 && (
                <div style={{ display: "flex", gap: 6, overflowX: "auto", padding: "0 12px 10px" }}>
                  {presets.map((p) => {
                    const selected = activeKeymap.package_name === `com.kukuvm.preset.${p.id}`;
                    return (
                      <button
                        key={p.id}
                        type="button"
                        className={`kr-btn ${selected ? "primary" : ""}`}
                        style={{ height: 28, minHeight: 28, fontSize: 11.5, flexShrink: 0 }}
                        onClick={() => onSelectPreset(p)}
                      >
                        {p.name}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>

            {isDesktopTarget && (
              <div className="kr-kuku-card-group" style={{ padding: 10, gap: 10 }}>
                <div className="kr-kuku-segmented">
                  <button
                    type="button"
                    className={`kr-kuku-seg-btn ${desktopTouchMode === "touch" ? "active" : ""}`}
                    onClick={() => onChangeDesktopTouchMode("touch")}
                  >
                    <span>{t("kuku.modeDirectTouch")}</span>
                    {desktopTouchMode === "touch" && (
                      <span className="kr-kuku-seg-indicator" aria-hidden="true" />
                    )}
                  </button>
                  <button
                    type="button"
                    className={`kr-kuku-seg-btn ${desktopTouchMode === "trackpad" ? "active" : ""}`}
                    onClick={() => onChangeDesktopTouchMode("trackpad")}
                  >
                    <span>{t("kuku.modeMousePtr")}</span>
                    {desktopTouchMode === "trackpad" && (
                      <span className="kr-kuku-seg-indicator" aria-hidden="true" />
                    )}
                  </button>
                </div>
                {desktopTouchMode === "touch" ? (
                  <div className="kr-kuku-row-item" style={{ padding: "4px 4px 2px" }}>
                    <span style={{ fontSize: 13.5, fontWeight: 500 }}>{t("kuku.virtualMouse")}</span>
                    <ToggleSwitch
                      checked={touchVirtualMouseEnabled}
                      onChange={() => onToggleTouchVirtualMouse?.()}
                    />
                  </div>
                ) : (
                  <div className="kr-kuku-row-item" style={{ padding: "4px 4px 2px" }}>
                    <span style={{ fontSize: 13.5, fontWeight: 500 }}>{t("kuku.showMouseBtns")}</span>
                    <ToggleSwitch checked={floatingMouseVisible} onChange={onToggleFloatingMouse} />
                  </div>
                )}
              </div>
            )}

            <div className="kr-kuku-card-group">
              <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("display")}>
                <span className="kr-kuku-nav-left">
                  <span>🖥</span>
                  <span>{t("kuku.menuDisplay")}</span>
                </span>
                <span className="kr-kuku-nav-right">
                  <span>
                    {fpsAuto
                      ? t("kuku.fpsDynamicSummary", { quality: qualitySummary })
                      : t("kuku.fpsSummary", { fps: targetFps, quality: qualitySummary })}
                  </span>
                  <span>›</span>
                </span>
              </button>

              <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("security")}>
                <span className="kr-kuku-nav-left">
                  <span>🛡</span>
                  <span>{t("kuku.menuSecurity")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>

              <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("peripherals")}>
                <span className="kr-kuku-nav-left">
                  <span>🔌</span>
                  <span>{t("kuku.menuPeripherals")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>

              <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("more")}>
                <span className="kr-kuku-nav-left">
                  <span>⊞</span>
                  <span>{t("kuku.menuMore")}</span>
                </span>
                <span className="kr-kuku-nav-right">
                  <span className={`kr-pro-transport-chip on-dark ${transportBadge.tone}`}>
                    {transportBadge.label}
                  </span>
                  <span>{rttDisplay} ms</span>
                  <span>›</span>
                </span>
              </button>

              {activeHost.supports_remote_ota && (
                <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("host_ota")}>
                  <span className="kr-kuku-nav-left">
                    <span>↻</span>
                    <span>{t("stage.hostOtaMenuBtn")}</span>
                  </span>
                  <span className="kr-kuku-nav-right">
                    <span
                      style={{
                        color: hasRemoteHostOtaUpdate(remoteHostUpdateStatus)
                          ? "#34d399"
                          : "rgba(212, 212, 216, 0.72)",
                      }}
                    >
                      {hasRemoteHostOtaUpdate(remoteHostUpdateStatus) &&
                      remoteHostUpdateStatus?.latest_version
                        ? `v${remoteHostUpdateStatus.latest_version.replace(/^v/i, "")}`
                        : (remoteHostUpdateStatus?.current_version || activeHost.host_app_version)
                        ? `v${(
                            remoteHostUpdateStatus?.current_version ||
                            activeHost.host_app_version ||
                            ""
                          ).replace(/^v/i, "")}`
                        : ""}
                    </span>
                    <span>›</span>
                  </span>
                </button>
              )}
            </div>

            <div className="kr-kuku-card-group">
              <button type="button" className="kr-kuku-nav-row" onClick={() => setPage("shortcuts")}>
                <span className="kr-kuku-nav-left">
                  <span>{isMacTarget ? "⌘" : "⊞"}</span>
                  <span>{t("kuku.menuShortcuts")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>
            </div>
          </>
        )}

        {page === "display" && (
          <>
            {renderBackHeader(t("kuku.menuDisplay"))}

            {(() => {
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
                <>
                  <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>
                    {t("kuku.mobileDefaultOrientTitle")}
                  </div>
                  <div className="kr-kuku-card-group" style={{ padding: 10, gap: 8 }}>
                    <div className="kr-kuku-segmented">
                      {orientOptions.map((opt) => {
                        const active = currentOrientMode === opt.mode;
                        return (
                          <button
                            key={opt.mode}
                            type="button"
                            className={`kr-kuku-seg-btn ${active ? "active" : ""}`}
                            style={{ height: 34, fontSize: 12 }}
                            onClick={() => {
                              const next = saveStageShortcutPreferences({
                                mobileDefaultOrientation: opt.mode,
                              });
                              setStagePrefs(next);
                            }}
                          >
                            <span>{opt.label}</span>
                            {active && (
                              <span className="kr-kuku-seg-indicator" aria-hidden="true" />
                            )}
                          </button>
                        );
                      })}
                    </div>
                    <div
                      style={{
                        fontSize: 11.5,
                        color: "rgba(161,161,170,0.88)",
                        lineHeight: 1.4,
                      }}
                    >
                      {t("kuku.mobileDefaultOrientDesc")}
                    </div>
                  </div>
                </>
              );
            })()}

            {(onToggleMobileNative1To1 || (isDesktopTarget && onMatchMobileScreenResolution)) && (
              <>
                <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>
                  {t("kuku.mobilePixelViewTitle")}
                </div>
                <div className="kr-kuku-card-group" style={{ padding: 10 }}>
                  <div
                    style={{
                      display: "grid",
                      gridTemplateColumns:
                        onToggleMobileNative1To1 && isDesktopTarget && onMatchMobileScreenResolution
                          ? "1fr 1fr"
                          : "1fr",
                      gap: 8,
                    }}
                  >
                    {onToggleMobileNative1To1 && (
                      <button
                        type="button"
                        className={`kr-kuku-seg-btn ${isMobileNative1To1 ? "active" : ""}`}
                        style={{ height: 36, fontSize: 12, padding: "0 8px" }}
                        onClick={() => {
                          onToggleMobileNative1To1();
                          onClose();
                        }}
                      >
                        {mobileNative1To1Zoom > 1.02
                          ? t("kuku.mobileNative1To1ActiveBtn", {
                              pct: Math.round(mobileNative1To1Zoom * 100),
                            })
                          : t("kuku.mobileNative1To1Btn")}
                      </button>
                    )}
                    {isDesktopTarget && onMatchMobileScreenResolution && (
                      <button
                        type="button"
                        disabled={switchingDisplayRes}
                        className="kr-kuku-seg-btn"
                        style={{ height: 36, fontSize: 12, padding: "0 8px" }}
                        onClick={() => {
                          if (switchingDisplayRes) return;
                          setSwitchingDisplayRes(true);
                          void Promise.resolve(onMatchMobileScreenResolution())
                            .then(() =>
                              remoteApi
                                .listRemoteDisplayModes(activeHost.host_id, activeTarget.id)
                                .catch(() => null)
                            )
                            .then((fresh) => {
                              if (fresh) setDisplayModesInfo(fresh);
                            })
                            .finally(() => setSwitchingDisplayRes(false));
                        }}
                      >
                        {mobileMatchedScreenLabel
                          ? t("kuku.matchMobileScreenBtn", { res: mobileMatchedScreenLabel })
                          : t("kuku.matchMobileScreenShortBtn")}
                      </button>
                    )}
                  </div>
                </div>
              </>
            )}

            {isDesktopTarget && activeTarget && (() => {
              const effectiveHiDpiOn =
                displayModesInfo?.current_hi_dpi !== undefined
                  ? Boolean(displayModesInfo.current_hi_dpi)
                  : hiDpiOverride ?? shouldAutoEnableHiDpi(isMacTarget);
              const canToggleHostHiDpi =
                displayModesInfo == null ||
                displayModesInfo.supports_hi_dpi !== false ||
                isMacTarget ||
                Boolean(activeTarget.capabilities.desktop?.is_virtual);
              return (
                <>
                  <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>
                    {t("stage.proHostDisplayResLabel")}
                  </div>
                  <div className="kr-kuku-card-group" style={{ padding: "8px 10px", gap: 10 }}>
                    <select
                      aria-label="mobile-host-display-resolution"
                      className="kr-input"
                      disabled={switchingDisplayRes}
                      value={(() => {
                        const cur = displayModesInfo?.current ?? activeTarget.resolution;
                        const orig = displayModesInfo?.original ?? activeTarget.resolution;
                        if (cur[0] === orig[0] && cur[1] === orig[1]) return "restore";
                        return `${cur[0]}x${cur[1]}`;
                      })()}
                      onChange={(e) => {
                        const raw = e.target.value;
                        let w = 0;
                        let h = 0;
                        if (raw !== "restore") {
                          const parts = raw.split("x").map(Number);
                          if (parts.length === 2 && parts[0] > 0 && parts[1] > 0) {
                            w = parts[0];
                            h = parts[1];
                          } else {
                            return;
                          }
                        }
                        const reqHiDpi =
                          raw === "restore"
                            ? null
                            : hiDpiOverride ?? (effectiveHiDpiOn ? true : null);
                        if (onRequestDisplayResolution) {
                          const orig = displayModesInfo?.original ?? activeTarget.resolution;
                          onRequestDisplayResolution(
                            raw === "restore"
                              ? {
                                  kind: "restore",
                                  width: 0,
                                  height: 0,
                                  hiDpi: null,
                                  displayLabel: t("stage.proHostDisplayResRestore", {
                                    w: orig[0],
                                    h: orig[1],
                                  }),
                                }
                              : {
                                  kind: "fixed",
                                  width: w,
                                  height: h,
                                  hiDpi: reqHiDpi,
                                  displayLabel: `${w}×${h}${reqHiDpi ? " (HiDPI)" : ""}`,
                                }
                          );
                          return;
                        }
                        setSwitchingDisplayRes(true);
                        void remoteApi
                          .setRemoteDisplayResolution(
                            activeHost.host_id,
                            activeTarget.id,
                            w,
                            h,
                            reqHiDpi
                          )
                          .then(() =>
                            remoteApi
                              .listRemoteDisplayModes(activeHost.host_id, activeTarget.id)
                              .catch(() => null)
                          )
                          .then((fresh) => {
                            if (fresh) setDisplayModesInfo(fresh);
                            void remoteApi.refreshHostTargets(activeHost.host_id).catch(() => {});
                          })
                          .catch(() => {})
                          .finally(() => setSwitchingDisplayRes(false));
                      }}
                      style={{ width: "100%", height: 34, fontSize: 12.5 }}
                    >
                      {(() => {
                        const orig = displayModesInfo?.original ?? activeTarget.resolution;
                        const modes = displayModesInfo?.modes ?? [
                          { width: orig[0], height: orig[1], is_native: true },
                        ];
                        return (
                          <>
                            <option value="restore">
                              {t("stage.proHostDisplayResRestore", { w: orig[0], h: orig[1] })}
                            </option>
                            {modes
                              .filter((m) => !(m.width === orig[0] && m.height === orig[1]))
                              .map((m) => (
                                <option
                                  key={`${m.width}x${m.height}`}
                                  value={`${m.width}x${m.height}`}
                                >
                                  {m.width}×{m.height}
                                  {m.has_hi_dpi && (effectiveHiDpiOn || !m.has_lo_dpi)
                                    ? " (HiDPI)"
                                    : ""}
                                </option>
                              ))}
                          </>
                        );
                      })()}
                    </select>

                    {savedDisplayResPolicy && (
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 8,
                          padding: "5px 9px",
                          borderRadius: 8,
                          background: "rgba(59, 130, 246, 0.14)",
                          border: "1px solid rgba(59, 130, 246, 0.3)",
                        }}
                      >
                        <span style={{ fontSize: 11.5, color: "#93c5fd", fontWeight: 550 }}>
                          {(() => {
                            const resLabel =
                              savedDisplayResPolicy.kind === "fit_window"
                                ? t("stage.proHostDisplayResFitWindow")
                                : `${savedDisplayResPolicy.width}×${savedDisplayResPolicy.height}${
                                    savedDisplayResPolicy.hiDpi ? " (HiDPI)" : ""
                                  }`;
                            return savedDisplayResPolicy.scope === "on_connect"
                              ? t("stage.resScopePolicyAutoPill", { res: resLabel })
                              : t("stage.resScopePolicyPermPill", { res: resLabel });
                          })()}
                        </span>
                        {onClearDisplayResolutionPolicy && (
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={onClearDisplayResolutionPolicy}
                            style={{ height: 22, minHeight: 22, padding: "0 8px", fontSize: 11 }}
                          >
                            {t("stage.resScopeClearRuleBtn")}
                          </button>
                        )}
                      </div>
                    )}

                    {canToggleHostHiDpi && (
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          justifyContent: "space-between",
                          gap: 10,
                          paddingTop: 2,
                        }}
                      >
                        <span style={{ fontSize: 13, color: "#f4f4f5" }}>
                          {t("stage.hiDpiToggleLabel")}
                        </span>
                        <ToggleSwitch
                          checked={effectiveHiDpiOn}
                          onChange={() => {
                            if (switchingDisplayRes) return;
                            const nextHiDpi = !effectiveHiDpiOn;
                            onChangeHiDpiOverride?.(nextHiDpi);
                            if (!virtualDispHiDpiTouched) {
                              setVirtualDispHiDpi(nextHiDpi);
                            }
                            const cur = displayModesInfo?.current ?? activeTarget.resolution;
                            const reqW = cur[0] || activeTarget.resolution[0] || 1920;
                            const reqH = cur[1] || activeTarget.resolution[1] || 1080;
                            setSwitchingDisplayRes(true);
                            const keepPerm = savedDisplayResPolicy?.scope === "permanent";
                            void remoteApi
                              .setRemoteDisplayResolution(
                                activeHost.host_id,
                                activeTarget.id,
                                reqW,
                                reqH,
                                nextHiDpi,
                                keepPerm
                              )
                              .then(() =>
                                remoteApi
                                  .listRemoteDisplayModes(activeHost.host_id, activeTarget.id)
                                  .catch(() => null)
                              )
                              .then((fresh) => {
                                if (fresh) setDisplayModesInfo(fresh);
                                const applied = fresh?.current ?? [reqW, reqH];
                                onShowToast?.(
                                  t(
                                    nextHiDpi
                                      ? "stage.hiDpiEnabledToast"
                                      : "stage.hiDpiDisabledToast",
                                    { res: `${applied[0]}×${applied[1]}` }
                                  )
                                );
                                void remoteApi
                                  .refreshHostTargets(activeHost.host_id)
                                  .catch(() => {});
                                void remoteApi
                                  .requestRemoteKeyframe(activeHost.host_id)
                                  .catch(() => {});
                              })
                              .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                              .finally(() => setSwitchingDisplayRes(false));
                          }}
                        />
                      </div>
                    )}
                  </div>
                </>
              );
            })()}

            <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>{t("kuku.lblFps")}</div>
            <div className="kr-kuku-card-group" style={{ padding: 10 }}>
              <div
                style={{
                  display: "grid",
                  gridTemplateColumns: "repeat(3, minmax(0, 1fr))",
                  gap: 6,
                }}
              >
                <button
                  type="button"
                  className={`kr-kuku-seg-btn ${fpsAuto ? "active" : ""}`}
                  style={{ height: 34, fontSize: 12 }}
                  onClick={() => onChangeTargetFps(null)}
                >
                  {t("kuku.fpsDynamic")}
                </button>
                {fpsOptions.map((fps) => (
                  <button
                    key={fps}
                    type="button"
                    className={`kr-kuku-seg-btn ${!fpsAuto && highlightedFps === fps ? "active" : ""}`}
                    style={{ height: 34, fontSize: 12 }}
                    onClick={() => onChangeTargetFps(fps)}
                  >
                    {t("kuku.fpsUnit", { fps })}
                  </button>
                ))}
              </div>
            </div>

            <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>{t("kuku.lblQuality")}</div>
            <div className="kr-kuku-card-group" style={{ padding: 10, gap: 10 }}>
              <div className="kr-kuku-segmented">
                <button
                  type="button"
                  className={`kr-kuku-seg-btn ${qualityTab === "preset" ? "active" : ""}`}
                  onClick={() => {
                    setQualityTab("preset");
                    if (customBitrateMbps != null) {
                      onApplyStreamQuality(qualityPreset, null);
                    }
                  }}
                >
                  {t("kuku.tabPresetQuality")}
                </button>
                <button
                  type="button"
                  className={`kr-kuku-seg-btn ${qualityTab === "custom" ? "active" : ""}`}
                  onClick={() => {
                    setQualityTab("custom");
                    if (customBitrateMbps == null) {
                      onApplyStreamQuality(
                        resolveMobileCustomBitratePreset(defaultCustomMbps, qualityPreset),
                        defaultCustomMbps
                      );
                    }
                  }}
                >
                  {t("kuku.tabCustomBitrate")}
                </button>
              </div>

              {qualityTab === "preset" ? (
                <div
                  style={{
                    display: "grid",
                    gridTemplateColumns: "repeat(3, minmax(0, 1fr))",
                    gap: 6,
                  }}
                >
                  {[
                    {
                      label: t("kuku.qAutoSmart"),
                      preset: "auto" as StreamQualityPreset,
                      active: qualityPreset === "auto",
                    },
                    {
                      label: t("kuku.q720p"),
                      preset: "p720" as StreamQualityPreset,
                      active:
                        qualityPreset === "p720" ||
                        qualityPreset === "smooth" ||
                        qualityPreset === "low" ||
                        qualityPreset === "ultra_low",
                    },
                    {
                      label: t("kuku.q1080p"),
                      preset: "p1080" as StreamQualityPreset,
                      active: qualityPreset === "p1080" || qualityPreset === "balanced",
                    },
                    {
                      label: t("kuku.q2k"),
                      preset: "p2k" as StreamQualityPreset,
                      active: qualityPreset === "p2k",
                    },
                    {
                      label: t("kuku.q4k"),
                      preset: "p4k" as StreamQualityPreset,
                      active: qualityPreset === "p4k" || qualityPreset === "ultra",
                    },
                    {
                      label: t("kuku.qOriginal"),
                      preset: "original" as StreamQualityPreset,
                      active: qualityPreset === "original",
                    },
                  ].map((opt) => {
                    const isSelected = customBitrateMbps == null && opt.active;
                    return (
                      <button
                        key={opt.preset}
                        type="button"
                        className={`kr-kuku-seg-btn ${isSelected ? "active" : ""}`}
                        style={{ height: 34, fontSize: 12 }}
                        onClick={() => onApplyStreamQuality(opt.preset, null)}
                      >
                        {opt.label}
                      </button>
                    );
                  })}
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 8, padding: "4px 2px" }}>
                  <div style={{ display: "flex", justifyContent: "space-between", fontSize: 13 }}>
                    <span>{t("kuku.targetBitrate")}</span>
                    <strong style={{ color: "#67e8f9" }}>
                      {(customBitrateMbps ?? defaultCustomMbps) < 1
                        ? `${Math.round((customBitrateMbps ?? 0.2) * 1000)} Kbps (${customBitrateMbps}M)`
                        : `${customBitrateMbps ?? defaultCustomMbps} Mbps`}
                    </strong>
                  </div>
                  <InteractiveRangeSlider
                    min={1}
                    max={50}
                    step={0.5}
                    value={customBitrateMbps ?? defaultCustomMbps}
                    onCommit={(val) => {
                      onApplyStreamQuality(
                        resolveMobileCustomBitratePreset(val, qualityPreset),
                        val
                      );
                    }}
                  />
                  <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                    {[2, 4, 8, 12, 20, 30, 50].map((mb) => (
                      <button
                        key={mb}
                        type="button"
                        className={`kr-btn ${customBitrateMbps === mb ? "primary" : ""}`}
                        style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5 }}
                        onClick={() => {
                          onApplyStreamQuality(
                            resolveMobileCustomBitratePreset(mb, qualityPreset),
                            mb
                          );
                        }}
                      >
                        {`${mb}M`}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.9)" }}>
                {t("kuku.estDataPerMin", { mb: estMbPerMin })}
              </div>
            </div>

            <div style={{ fontSize: 12, color: "rgba(212,212,216,0.72)" }}>
              {t("kuku.multiMonitorTitle")}
            </div>
            <div className="kr-kuku-card-group">
              {switchableTargets.map(({ host, target }) => {
                const selected =
                  host.host_id === activeHost.host_id && target.id === activeTarget.id;
                const isVirt = Boolean(target.capabilities.desktop?.is_virtual);
                return (
                  <div
                    key={`${host.host_id}:${target.id}`}
                    style={{ display: "flex", alignItems: "center", gap: 6, paddingRight: isVirt ? 8 : 0 }}
                  >
                    <button
                      type="button"
                      className="kr-kuku-nav-row"
                      style={{ flex: 1, minWidth: 0 }}
                      onClick={() => {
                        onSelectTarget(host, target);
                        onClose();
                      }}
                    >
                      <span className="kr-kuku-nav-left">
                        <span
                          style={{
                            width: 16,
                            height: 16,
                            borderRadius: 999,
                            border: `2px solid ${selected ? "var(--accent, #2563eb)" : "rgba(255,255,255,0.35)"}`,
                            background: selected ? "var(--accent, #2563eb)" : "transparent",
                            display: "inline-block",
                            flexShrink: 0,
                          }}
                        />
                        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                          {target.name}
                        </span>
                      </span>
                      <span className="kr-kuku-nav-right" style={{ flexShrink: 0 }}>
                        {target.resolution[0]}×{target.resolution[1]} · {target.refresh_rate}Hz
                      </span>
                    </button>
                    {isVirt && host.host_id === activeHost.host_id && (
                      <button
                        type="button"
                        className="kr-btn"
                        disabled={virtualDispBusy}
                        style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5, flexShrink: 0 }}
                        onClick={() => {
                          setVirtualDispBusy(true);
                          void remoteApi
                            .removeRemoteVirtualDisplay(activeHost.host_id, target.id)
                            .then(async (updated) => {
                              onUntrackVirtualDisplay?.(activeHost.host_id, target.id);
                              await onRefreshHosts?.();
                              if (activeTarget.id === target.id && updated[0]) {
                                onSelectTarget({ ...activeHost, targets: updated }, updated[0]);
                              }
                              onShowToast?.(t("stage.virtualDisplayRemovedToast"));
                            })
                            .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                            .finally(() => setVirtualDispBusy(false));
                        }}
                      >
                        {t("stage.removeVirtualDisplayBtn")}
                      </button>
                    )}
                  </div>
                );
              })}

              {isDesktopTarget && activeTarget.capabilities.desktop?.supports_virtual_display !== false && (
                <div
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 8,
                    padding: "10px 12px",
                    borderTop: "1px solid rgba(255,255,255,0.08)",
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 8,
                    }}
                  >
                    <span style={{ fontSize: 12, color: "rgba(212,212,216,0.8)" }}>
                      {t("stage.virtualDisplaySectionTitle")}
                    </span>
                    <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                      <span style={{ fontSize: 11.5, color: "rgba(212,212,216,0.85)" }}>
                        {t("stage.virtualDisplayHiDpiToggle")}
                      </span>
                      <ToggleSwitch
                        checked={virtualDispHiDpi}
                        onChange={() => {
                          setVirtualDispHiDpiTouched(true);
                          setVirtualDispHiDpi((v) => !v);
                        }}
                      />
                    </div>
                  </div>
                  <button
                    type="button"
                    className={`kr-btn ${activeTarget.capabilities.desktop?.is_virtual ? "danger" : "primary"}`}
                    disabled={virtualDispBusy}
                    style={{ height: 34, minHeight: 34, fontSize: 12, width: "100%" }}
                    onClick={() => {
                      setVirtualDispBusy(true);
                      if (activeTarget.capabilities.desktop?.is_virtual) {
                        void remoteApi
                          .removeRemoteVirtualDisplay(activeHost.host_id, activeTarget.id)
                          .then(async (updated) => {
                            onUntrackVirtualDisplay?.(activeHost.host_id, activeTarget.id);
                            await onRefreshHosts?.();
                            if (updated[0]) {
                              onSelectTarget({ ...activeHost, targets: updated }, updated[0]);
                            }
                            onShowToast?.(t("stage.virtualDisplayRemovedToast"));
                            onClose();
                          })
                          .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                          .finally(() => setVirtualDispBusy(false));
                        return;
                      }
                      const matched = computeMatchedSecondDisplayResolution(isMacTarget);
                      const beforeIds = new Set(activeHost.targets.map((tg) => tg.id));
                      void remoteApi
                        .createRemoteVirtualDisplay(
                          activeHost.host_id,
                          matched.width,
                          matched.height,
                          60,
                          virtualDispHiDpi,
                          null
                        )
                        .then(async (updated) => {
                          await onRefreshHosts?.();
                          const newest =
                            updated.find((tg) => !beforeIds.has(tg.id) && tg.capabilities.desktop?.is_virtual) ??
                            [...updated].reverse().find((tg) => tg.capabilities.desktop?.is_virtual) ??
                            updated[updated.length - 1];
                          if (newest) {
                            onTrackVirtualDisplay?.(activeHost.host_id, newest.id);
                            onSelectTarget({ ...activeHost, targets: updated }, newest);
                          }
                          onShowToast?.(
                            t("stage.virtualDisplayCreatedToast", {
                              w: matched.width,
                              h: matched.height,
                              hz: 60,
                            })
                          );
                          onClose();
                        })
                        .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                        .finally(() => setVirtualDispBusy(false));
                    }}
                  >
                    {activeTarget.capabilities.desktop?.is_virtual
                      ? t("secondDisplay.oneTapDisableBtn")
                      : t("secondDisplay.oneTapEnableBtn")}
                  </button>
                  <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 6 }}>
                    {[
                      { label: "+ 1080p", w: 1920, h: 1080, hz: 60 },
                      { label: "+ 2K 144Hz", w: 2560, h: 1440, hz: 144 },
                      { label: "+ 4K", w: 3840, h: 2160, hz: 60 },
                    ].map((preset) => (
                      <button
                        key={preset.label}
                        type="button"
                        className="kr-btn"
                        disabled={virtualDispBusy}
                        style={{ height: 32, minHeight: 32, fontSize: 11.5 }}
                        onClick={() => {
                          const beforeIds = new Set(activeHost.targets.map((tg) => tg.id));
                          setVirtualDispBusy(true);
                          void remoteApi
                            .createRemoteVirtualDisplay(
                              activeHost.host_id,
                              preset.w,
                              preset.h,
                              preset.hz,
                              virtualDispHiDpi,
                              null
                            )
                            .then(async (updated) => {
                              await onRefreshHosts?.();
                              const newest =
                                updated.find((tg) => !beforeIds.has(tg.id) && tg.capabilities.desktop?.is_virtual) ??
                                [...updated]
                                  .reverse()
                                  .find((tg) => tg.capabilities.desktop?.is_virtual) ??
                                updated[updated.length - 1];
                              if (newest) {
                                onTrackVirtualDisplay?.(activeHost.host_id, newest.id);
                                onSelectTarget({ ...activeHost, targets: updated }, newest);
                              }
                              onShowToast?.(
                                t("stage.virtualDisplayCreatedToast", {
                                  w: preset.w,
                                  h: preset.h,
                                  hz: preset.hz,
                                })
                              );
                              onClose();
                            })
                            .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                            .finally(() => setVirtualDispBusy(false));
                        }}
                      >
                        {preset.label}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          </>
        )}

        {page === "security" && (
          <>
            {renderBackHeader(t("kuku.menuSecurity"))}

            <div className="kr-kuku-card-group">
              <div className="kr-kuku-row-item">
                <div>
                  <div style={{ fontSize: 14, fontWeight: 600 }}>{t("kuku.secBlackoutTitle")}</div>
                  <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)", marginTop: 2 }}>
                    {t("kuku.secBlackoutDesc")}
                  </div>
                </div>
                <ToggleSwitch checked={blackoutEnabled} onChange={onToggleBlackout} />
              </div>

              <div className="kr-kuku-row-item" style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                  <div>
                    <div style={{ fontSize: 14, fontWeight: 600 }}>{t("kuku.secAutoUnlockTitle")}</div>
                    <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)", marginTop: 2 }}>
                      {t("kuku.secAutoUnlockDesc")}
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={autoUnlockEnabled}
                    onChange={() => onChangeAutoUnlock(!autoUnlockEnabled, autoUnlockPassword)}
                  />
                </div>
                {autoUnlockEnabled && (
                  <div style={{ display: "flex", gap: 8 }}>
                    <input
                      type="password"
                      className="kr-input"
                      style={{ flex: 1, height: 34, fontSize: 13 }}
                      value={autoUnlockPassword}
                      onChange={(e) => onChangeAutoUnlock(true, e.target.value)}
                      placeholder={t("kuku.secAutoUnlockPh")}
                    />
                    <button
                      type="button"
                      className="kr-btn primary"
                      style={{ height: 34, minHeight: 34, fontSize: 12 }}
                      disabled={!autoUnlockPassword}
                      onClick={() => {
                        onTriggerAutoUnlockNow();
                        onClose();
                      }}
                    >
                      {t("kuku.secUnlockNowBtn")}
                    </button>
                  </div>
                )}
              </div>

              <div className="kr-kuku-row-item">
                <span style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.secLockOnExit")}</span>
                <ToggleSwitch checked={lockHostOnExit} onChange={onToggleLockHostOnExit} />
              </div>

              {onToggleRemoteAudio && (
                <div className="kr-kuku-row-item" style={{ alignItems: "flex-start", gap: 10 }}>
                  <div style={{ flex: 1, minWidth: 0 }}>
                    <div style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.remoteAudioTitle")}</div>
                    <div style={{ fontSize: 11.5, color: "rgba(255,255,255,0.58)", marginTop: 2, lineHeight: 1.4 }}>
                      {t("kuku.remoteAudioDesc")}
                    </div>
                  </div>
                  <ToggleSwitch checked={remoteAudioEnabled} onChange={onToggleRemoteAudio} />
                </div>
              )}

              <div className="kr-kuku-row-item">
                <span style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.secHostMute")}</span>
                <ToggleSwitch checked={hostMuted} onChange={onToggleHostMuted} />
              </div>

              <div className="kr-kuku-row-item">
                <span style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.secRestoreSound")}</span>
                <ToggleSwitch checked={restoreSoundOnExit} onChange={onToggleRestoreSoundOnExit} />
              </div>
            </div>
          </>
        )}

        {page === "peripherals" && (
          <>
            {renderBackHeader(t("kuku.menuPeripherals"))}

            <div className="kr-kuku-card-group">
              <div className="kr-kuku-row-item">
                <span>{isMacTarget ? t("kuku.periphKbdMac") : t("kuku.periphKbdStd")}</span>
                <ToggleSwitch checked={smartMacWinMap} onChange={onToggleSmartMacWinMap} />
              </div>

              <div className="kr-kuku-row-item">
                <div style={{ minWidth: 0, paddingRight: 8 }}>
                  <div style={{ fontSize: 14, fontWeight: 500 }}>
                    {t("stage.proMagicKeyboardGrab")}
                  </div>
                  <div
                    style={{
                      fontSize: 11.5,
                      color: "rgba(161,161,170,0.85)",
                      marginTop: 2,
                      lineHeight: 1.35,
                    }}
                  >
                    {t("stage.proMagicKeyboardGrabDesc")}
                  </div>
                </div>
                <ToggleSwitch
                  checked={stagePrefs.captureSystemShortcuts}
                  onChange={() => {
                    const next = saveStageShortcutPreferences({
                      captureSystemShortcuts: !stagePrefs.captureSystemShortcuts,
                    });
                    setStagePrefs(next);
                  }}
                />
              </div>

              <div className="kr-kuku-row-item">
                <div style={{ minWidth: 0, paddingRight: 8 }}>
                  <div style={{ fontSize: 14, fontWeight: 500 }}>
                    {t("stage.proTrackpadPassthrough")}
                  </div>
                  <div
                    style={{
                      fontSize: 11.5,
                      color: "rgba(161,161,170,0.85)",
                      marginTop: 2,
                      lineHeight: 1.35,
                    }}
                  >
                    {t("stage.proTrackpadPassthroughDesc")}
                  </div>
                </div>
                <ToggleSwitch
                  checked={stagePrefs.trackpadGesturePassthrough}
                  onChange={() => {
                    const next = saveStageShortcutPreferences({
                      trackpadGesturePassthrough: !stagePrefs.trackpadGesturePassthrough,
                    });
                    setStagePrefs(next);
                  }}
                />
              </div>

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
                  <div
                    className="kr-kuku-row-item"
                    style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}
                  >
                    <div>
                      <div style={{ fontSize: 14, fontWeight: 500 }}>
                        {t("kuku.imeShortcutBarTitle")}
                      </div>
                      <div
                        style={{
                          fontSize: 11.5,
                          color: "rgba(161,161,170,0.85)",
                          marginTop: 2,
                          lineHeight: 1.4,
                        }}
                      >
                        {t("kuku.imeShortcutBarDesc")}
                      </div>
                    </div>
                    <div className="kr-kuku-segmented">
                      {imeBarOptions.map((opt) => {
                        const active = currentImeBarMode === opt.mode;
                        return (
                          <button
                            key={opt.mode}
                            type="button"
                            className={`kr-kuku-seg-btn ${active ? "active" : ""}`}
                            style={{ height: 34, fontSize: 12 }}
                            onClick={() => {
                              const next = saveStageShortcutPreferences({
                                mobileImeShortcutBarMode: opt.mode,
                              } as Partial<StageShortcutPreferences>);
                              setStagePrefs(next);
                            }}
                          >
                            <span>{opt.label}</span>
                            {active && (
                              <span className="kr-kuku-seg-indicator" aria-hidden="true" />
                            )}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })()}

              {isDesktopTarget && (
                <>
                  <div className="kr-kuku-row-item" style={{ flexDirection: "column", alignItems: "stretch", gap: 6 }}>
                    <div style={{ display: "flex", justifyContent: "space-between", fontSize: 13.5 }}>
                      <span>{t("kuku.periphPtrSpeed")}</span>
                      <strong style={{ color: "#67e8f9" }}>{pointerSpeed.toFixed(1)}x</strong>
                    </div>
                    <InteractiveRangeSlider
                      min={0.6}
                      max={2.2}
                      step={0.1}
                      value={pointerSpeed}
                      onCommit={(val) => onChangePointerSpeed(val)}
                    />
                  </div>

                  {activeTarget.capabilities.desktop?.supports_hide_host_cursor !== false &&
                    onToggleHostCursorHidden && (
                      <div className="kr-kuku-row-item">
                        <div>
                          <div style={{ fontSize: 14, fontWeight: 500 }}>
                            {t("stage.hideHostCursorBtn")}
                          </div>
                          <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)" }}>
                            {t("stage.hideHostCursorDesc")}
                          </div>
                        </div>
                        <ToggleSwitch
                          checked={hostCursorHidden}
                          onChange={onToggleHostCursorHidden}
                        />
                      </div>
                    )}

                  <div className="kr-kuku-row-item">
                    <div>
                      <div style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.periphAutoHideTitle")}</div>
                      <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)" }}>
                        {t("kuku.periphAutoHideDesc")}
                      </div>
                    </div>
                    <ToggleSwitch checked={autoHideCursor} onChange={onToggleAutoHideCursor} />
                  </div>

                  <div className="kr-kuku-row-item">
                    <div>
                      <div style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.periphEdgeZonesTitle")}</div>
                      <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)" }}>
                        {t("kuku.periphEdgeZonesDesc")}
                      </div>
                    </div>
                    <ToggleSwitch checked={edgeShortcutsVisible} onChange={onToggleEdgeShortcuts} />
                  </div>
                </>
              )}

              <div className="kr-kuku-row-item">
                <span>{t("kuku.periphGamepad")}</span>
                <span style={{ fontSize: 12.5, color: gamepadConnected ? "#34d399" : "rgba(161,161,170,0.85)" }}>
                  {gamepadConnected ? t("kuku.periphConnected") : t("kuku.periphNone")}
                </span>
              </div>
            </div>

            <div className="kr-kuku-card-group">
              <div className="kr-kuku-row-item">
                <span>{t("kuku.microphone")}</span>
                <ToggleSwitch checked={micEnabled} onChange={onToggleMic} />
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.periphShowMicQuick")}</span>
                <ToggleSwitch checked={showMicInQuickBar} onChange={onToggleShowMicInQuickBar} />
              </div>
            </div>
          </>
        )}

        {page === "more" && (
          <>
            {renderBackHeader(t("kuku.menuMore"))}

            <div className="kr-kuku-card-group">
              <button
                type="button"
                className="kr-kuku-nav-row"
                onClick={() => {
                  onClose();
                  onOpenFileTransfer();
                }}
              >
                <span className="kr-kuku-nav-left">
                  <span>📁</span>
                  <span>{t("kuku.moreFileTransfer")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>

              <button
                type="button"
                className="kr-kuku-nav-row"
                onClick={() => setPage("network")}
              >
                <span className="kr-kuku-nav-left">
                  <span>📶</span>
                  <span>{t("kuku.moreNetworkStatus")}</span>
                </span>
                <span className="kr-kuku-nav-right">
                  <span style={{ color: "#34d399" }}>{rttDisplay} ms</span>
                  <span>›</span>
                </span>
              </button>

              <button
                type="button"
                className="kr-kuku-nav-row"
                onClick={() => {
                  onClose();
                  onEnterMiniWindow();
                }}
              >
                <span className="kr-kuku-nav-left">
                  <span>⧉</span>
                  <span>{t("kuku.miniWindow")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>

              <div className="kr-kuku-row-item">
                <div style={{ minWidth: 0, flex: 1, paddingRight: 8 }}>
                  <div style={{ fontSize: 14, fontWeight: 500 }}>
                    {t("stage.prefKeepConnOnExitTitle")}
                  </div>
                  <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)", marginTop: 2, lineHeight: 1.4 }}>
                    {t("stage.prefKeepConnOnExitDesc")}
                  </div>
                </div>
                <ToggleSwitch
                  checked={stagePrefs.keepConnectionOnStageExit}
                  onChange={() =>
                    setStagePrefs((prev) =>
                      saveStageShortcutPreferences({
                        ...prev,
                        keepConnectionOnStageExit: !prev.keepConnectionOnStageExit,
                      })
                    )
                  }
                />
              </div>

              {!isWebControllerRuntime() && (
                <div className="kr-kuku-row-item">
                  <div style={{ minWidth: 0, flex: 1, paddingRight: 8 }}>
                    <div style={{ fontSize: 14, fontWeight: 500 }}>
                      {t("stage.prefMobileAutoPipTitle")}
                    </div>
                    <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)", marginTop: 2, lineHeight: 1.4 }}>
                      {t("stage.prefMobileAutoPipDesc")}
                    </div>
                  </div>
                  <ToggleSwitch
                    checked={stagePrefs.mobileAutoPipOnBackground}
                    onChange={() =>
                      setStagePrefs((prev) =>
                        saveStageShortcutPreferences({
                          ...prev,
                          mobileAutoPipOnBackground: !prev.mobileAutoPipOnBackground,
                        })
                      )
                    }
                  />
                </div>
              )}

              <div className="kr-kuku-row-item">
                <span>{t("kuku.moreAutoHideBar")}</span>
                <ToggleSwitch checked={autoHideToolbar} onChange={onToggleAutoHideToolbar} />
              </div>

              {onToggleShowHudStats && (
                <div className="kr-kuku-row-item">
                  <div>
                    <div style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.showHudStatsTitle")}</div>
                    <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)" }}>
                      {t("kuku.showHudStatsDesc")}
                    </div>
                  </div>
                  <ToggleSwitch checked={showHudStats} onChange={onToggleShowHudStats} />
                </div>
              )}

              {onToggleAutoClipboard && (
                <div className="kr-kuku-row-item">
                  <span>{t("kuku.moreAutoClip")}</span>
                  <ToggleSwitch checked={autoClipboard} onChange={onToggleAutoClipboard} />
                </div>
              )}

              <button
                type="button"
                className="kr-kuku-nav-row"
                onClick={() => {
                  onClose();
                  onOpenGestureGuide();
                }}
              >
                <span className="kr-kuku-nav-left">
                  <span>📖</span>
                  <span>{t("kuku.moreGuide")}</span>
                </span>
                <span className="kr-kuku-nav-right">›</span>
              </button>
            </div>

            <div style={{ display: "grid", gridTemplateColumns: onPasteLocalBundleToRemote ? "1fr 1fr 1fr" : "1fr 1fr", gap: 8 }}>
              <button
                type="button"
                className="kr-btn"
                onClick={() => {
                  onPushClipboard();
                  onClose();
                }}
              >
                {t("kuku.morePushClip")}
              </button>
              <button
                type="button"
                className="kr-btn"
                onClick={() => {
                  onPullClipboard();
                  onClose();
                }}
              >
                {t("kuku.morePullClip")}
              </button>
              {onPasteLocalBundleToRemote && (
                <button
                  type="button"
                  className="kr-btn primary"
                  onClick={() => {
                    onPasteLocalBundleToRemote();
                    onClose();
                  }}
                >
                  {t("stage.pasteLocalBundleBtn")}
                </button>
              )}
            </div>
          </>
        )}

        {page === "network" && (
          <>
            {renderBackHeader(t("kuku.moreNetworkStatus"), "more")}
            <div className="kr-kuku-card-group">
              {onToggleShowHudStats && (
                <div className="kr-kuku-row-item">
                  <div>
                    <div style={{ fontSize: 14, fontWeight: 500 }}>{t("kuku.showHudStatsTitle")}</div>
                    <div style={{ fontSize: 11.5, color: "rgba(161,161,170,0.85)" }}>
                      {t("kuku.showHudStatsDesc")}
                    </div>
                  </div>
                  <ToggleSwitch checked={showHudStats} onChange={onToggleShowHudStats} />
                </div>
              )}
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netTransport")}</span>
                <strong style={{ color: "#67e8f9" }}>
                  {isHostOnLan(activeHost)
                    ? udpFastActive
                      ? t("kuku.netLanUdp")
                      : t("kuku.netLanDirect")
                    : activeHost.transport_kind === "direct_p2p"
                    ? udpFastActive
                      ? t("kuku.netKrpUdp")
                      : t("kuku.netDirectP2p")
                    : activeHost.transport_kind === "self_hosted_relay"
                    ? udpFastActive
                      ? t("kuku.netSelfRelayUdp")
                      : t("kuku.netSelfRelay")
                    : udpFastActive
                    ? t("kuku.netRelayUdp")
                    : t("kuku.netOfficialRelay")}
                </strong>
              </div>
              {isHostOnLan(activeHost) && formatCleanPeerAddr(activeHost.addr) && (
                <div className="kr-kuku-row-item">
                  <span>{t("proHome.telemLanAddr")}</span>
                  <strong style={{ color: "#34d399" }}>
                    {formatCleanPeerAddr(activeHost.addr)}
                  </strong>
                </div>
              )}
              {isHostDirectWanP2p(activeHost) && formatCleanPeerAddr(activeHost.addr) && (
                <div className="kr-kuku-row-item">
                  <span>{t("proHome.telemP2pAddr")}</span>
                  <strong style={{ color: "#38bdf8" }}>
                    {formatCleanPeerAddr(activeHost.addr)}
                  </strong>
                </div>
              )}
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netRtt")}</span>
                <strong style={{ color: "#34d399" }}>{rttDisplay} ms</strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netSessionState")}</span>
                <strong
                  style={{
                    color:
                      pipelineDiag?.sessionState === "degraded" ? "#f59e0b" : "#34d399",
                  }}
                >
                  {pipelineDiag?.sessionState === "degraded"
                    ? t("kuku.netStateDegraded")
                    : pipelineDiag?.sessionState === "still"
                    ? t("kuku.netStateStill")
                    : t("kuku.netStateHealthy")}
                </strong>
              </div>
              {udpFastActive && (
                <div className="kr-kuku-row-item">
                  <span>{t("kuku.netFecStatus")}</span>
                  <strong
                    style={{
                      color: pipelineDiag?.fecActive ? "#67e8f9" : "#34d399",
                    }}
                  >
                    {pipelineDiag?.fecActive
                      ? t("kuku.netFecActive", { count: pipelineDiag.fecRecovered })
                      : (pipelineDiag?.fecRecovered ?? 0) > 0
                      ? t("kuku.netFecStandbyRecovered", {
                          count: pipelineDiag?.fecRecovered ?? 0,
                        })
                      : t("kuku.netFecSuppressed")}
                  </strong>
                </div>
              )}
              {pipelineDiag && (
                <div className="kr-kuku-row-item">
                  <span>{t("kuku.netPipelineStages")}</span>
                  <strong style={{ fontVariantNumeric: "tabular-nums" }}>
                    {pipelineDiag.captureMs.toFixed(1)} / {pipelineDiag.encodeMs.toFixed(1)} /{" "}
                    {pipelineDiag.pacerMs.toFixed(1)} / {pipelineDiag.decodeMs.toFixed(1)} ms
                  </strong>
                </div>
              )}
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netLiveSpeed")}</span>
                <strong style={{ color: "#67e8f9" }}>
                  {liveSpeedKbps / 8 < 0.5
                    ? t("kuku.netIdleZeroSpeed")
                    : liveSpeedKbps / 8 >= 1024
                    ? `${(liveSpeedKbps / 8 / 1024).toFixed(2)} MB/s`
                    : `${Math.max(1, Math.round(liveSpeedKbps / 8))} KB/s`}
                </strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netFpsCap")}</span>
                <strong>
                  {streamStats.fps > 0 ? `${streamStats.fps} FPS` : t("kuku.netIdleZeroFps")} / {targetFps} FPS
                </strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netRes")}</span>
                <strong>
                  {streamStats.w || activeTarget.resolution[0]} × {streamStats.h || activeTarget.resolution[1]}
                </strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netCodec")}</span>
                <strong>{activeCodecLabel}</strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netBitrate")}</span>
                <strong>
                  {effectiveMbps < 1
                    ? `${Math.round(effectiveMbps * 1000)} Kbps`
                    : `${effectiveMbps.toFixed(1)} Mbps`}
                </strong>
              </div>
              <div className="kr-kuku-row-item">
                <span>{t("kuku.netTraffic")}</span>
                <strong>{trafficMb.toFixed(2)} MB</strong>
              </div>
            </div>
          </>
        )}

        {page === "host_ota" && activeHost.supports_remote_ota && (() => {
          const hostSt = remoteHostUpdateStatus;
          const hostCurVer = hostSt?.current_version || activeHost.host_app_version || "";
          const otaActive = isRemoteHostOtaActive(hostSt) || triggeringHostOta;
          const otaDone = isRemoteHostOtaDone(hostSt);
          const otaError = isRemoteHostOtaError(hostSt);
          const hasUpdate = hasRemoteHostOtaUpdate(hostSt);
          const pct = hostSt ? Math.min(100, Math.max(0, Math.round(hostSt.percent || 0))) : 0;
          const tierBg =
            hostSt?.update_mode === "ui_hot"
              ? "rgba(34, 197, 94, 0.18)"
              : hostSt?.update_mode === "core_silent"
              ? "rgba(99, 102, 241, 0.24)"
              : "rgba(245, 158, 11, 0.18)";
          const tierColor =
            hostSt?.update_mode === "ui_hot"
              ? "#4ade80"
              : hostSt?.update_mode === "core_silent"
              ? "#a5b4fc"
              : "#fbbf24";

          return (
            <>
              {renderBackHeader(t("stage.hostOtaMenuBtn"))}
              <div className="kr-kuku-card-group">
                <div className="kr-kuku-row-item" style={{ flexWrap: "wrap", gap: 8 }}>
                  <span style={{ fontSize: 13.5 }}>{t("stage.hostOtaCurrentVerLabel")}</span>
                  <strong style={{ fontVariantNumeric: "tabular-nums", color: "#fff" }}>
                    {hostCurVer ? `v${hostCurVer.replace(/^v/i, "")}` : "—"}
                  </strong>
                </div>

                {hasUpdate && hostSt?.latest_version && (
                  <div className="kr-kuku-row-item" style={{ flexWrap: "wrap", gap: 8 }}>
                    <span style={{ fontSize: 13.5 }}>{t("stage.hostOtaTargetVerLabel")}</span>
                    <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                      <strong style={{ color: "#34d399", fontVariantNumeric: "tabular-nums" }}>
                        v{hostSt.latest_version.replace(/^v/i, "")}
                      </strong>
                      {hostSt.file_size_bytes > 0 && (
                        <span style={{ fontSize: 11.5, color: "rgba(212,212,216,0.72)" }}>
                          {formatRemoteHostOtaBytes(hostSt.file_size_bytes)}
                        </span>
                      )}
                    </div>
                  </div>
                )}

                {hostSt && hostSt.update_mode !== "none" && (
                  <div className="kr-kuku-row-item" style={{ flexWrap: "wrap", gap: 8 }}>
                    <span style={{ fontSize: 13.5 }}>{t("stage.hostOtaModeLabel")}</span>
                    <span
                      style={{
                        fontSize: 11.5,
                        fontWeight: 600,
                        padding: "3px 9px",
                        borderRadius: 999,
                        background: tierBg,
                        color: tierColor,
                      }}
                    >
                      {getRemoteHostOtaTierLabel(hostSt.update_mode, t)}
                    </span>
                  </div>
                )}

                {hostSt && (otaActive || otaDone || otaError) && (
                  <div
                    className="kr-kuku-row-item"
                    style={{ flexDirection: "column", alignItems: "stretch", gap: 8 }}
                  >
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 8,
                        fontSize: 12.5,
                        color: otaError ? "#fca5a5" : otaDone ? "#4ade80" : "#e4e4e7",
                      }}
                    >
                      <span style={{ minWidth: 0, wordBreak: "break-word" }}>
                        {getRemoteHostOtaStageLabel(hostSt, t)}
                      </span>
                      <strong style={{ fontVariantNumeric: "tabular-nums", flexShrink: 0 }}>
                        {pct}%
                      </strong>
                    </div>
                    <div
                      role="progressbar"
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={pct}
                      style={{
                        width: "100%",
                        height: 6,
                        borderRadius: 999,
                        background: "rgba(255, 255, 255, 0.14)",
                        overflow: "hidden",
                      }}
                    >
                      <div
                        style={{
                          width: `${Math.max(otaActive ? 6 : 0, pct)}%`,
                          height: "100%",
                          borderRadius: 999,
                          background: otaError
                            ? "#ef4444"
                            : otaDone
                            ? "#22c55e"
                            : "linear-gradient(90deg, #6366f1 0%, #22d3ee 100%)",
                          transition: "width 0.16s ease",
                        }}
                      />
                    </div>
                  </div>
                )}

                {hostSt?.changelog && hasUpdate && (
                  <div
                    className="kr-kuku-row-item"
                    style={{
                      flexDirection: "column",
                      alignItems: "stretch",
                      gap: 4,
                      fontSize: 12,
                      color: "rgba(212,212,216,0.85)",
                      lineHeight: 1.5,
                    }}
                  >
                    {hostSt.changelog}
                  </div>
                )}
              </div>

              <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ flex: "1 1 120px", minHeight: 40 }}
                  disabled={checkingHostOta || otaActive}
                  onClick={() => {
                    setCheckingHostOta(true);
                    void remoteApi
                      .checkRemoteHostUpdate(activeHost.host_id)
                      .then((st) => {
                        onUpdateRemoteHostUpdateStatus?.(st);
                        if (!hasRemoteHostOtaUpdate(st)) {
                          onShowToast?.(
                            t("stage.hostOtaLatestToast", {
                              version: st.current_version.replace(/^v/i, ""),
                            })
                          );
                        }
                      })
                      .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                      .finally(() => setCheckingHostOta(false));
                  }}
                >
                  {checkingHostOta ? t("stage.hostOtaChecking") : t("stage.hostOtaCheckBtn")}
                </button>
                {hasUpdate && (
                  <button
                    type="button"
                    className="kr-btn primary"
                    style={{ flex: "1 1 140px", minHeight: 40 }}
                    disabled={otaActive}
                    onClick={() => {
                      setTriggeringHostOta(true);
                      void remoteApi
                        .triggerRemoteHostUpdate(
                          activeHost.host_id,
                          hostSt?.latest_version ?? null,
                          true
                        )
                        .then((st) => {
                          onUpdateRemoteHostUpdateStatus?.(st);
                        })
                        .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
                        .finally(() => setTriggeringHostOta(false));
                    }}
                  >
                    {otaActive ? t("stage.hostOtaUpdatingBtn") : t("stage.hostOtaUpdateNowBtn")}
                  </button>
                )}
              </div>
            </>
          );
        })()}

        {page === "shortcuts" && (
          <>
            {renderBackHeader(t("kuku.menuShortcuts"))}
            {isDesktopTarget ? (
              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                {[
                  { label: isMacTarget ? t("kuku.scMissionMac") : t("kuku.scTaskViewWin"), combo: "mission_control" },
                  ...(isMacTarget
                    ? [
                        { label: t("stage.macSpaceLeft"), combo: "space_left" },
                        { label: t("stage.macSpaceRight"), combo: "space_right" },
                        { label: t("stage.macAppExpose"), combo: "app_expose" },
                        { label: t("stage.macLaunchpad"), combo: "launchpad" },
                      ]
                    : []),
                  { label: t("kuku.scShowDesktop"), combo: "show_desktop" },
                  { label: isMacTarget ? t("kuku.scSwitchMac") : t("kuku.scSwitchWin"), combo: isMacTarget ? "cmd+tab" : "alt_tab" },
                  { label: isMacTarget ? t("kuku.scSpotlight") : t("kuku.scTaskMgr"), combo: isMacTarget ? "cmd_space" : "task_manager" },
                  { label: isMacTarget ? t("kuku.scForceQuitMac") : t("kuku.scTaskMgr"), combo: "force_quit" },
                  { label: t("kuku.scScreenshot"), combo: "screenshot" },
                  { label: t("kuku.scLock"), combo: "lock_screen" },
                  { label: t("kuku.scCloseWin"), combo: "close_window" },
                  { label: t("kuku.scCopy"), combo: "copy" },
                  { label: t("kuku.scPaste"), combo: "paste" },
                  { label: t("kuku.scSelectAll"), combo: "select_all" },
                  { label: t("kuku.scUndo"), combo: "undo" },
                ].map((item) => (
                  <button
                    key={item.combo}
                    type="button"
                    className="kr-btn"
                    style={{ justifyContent: "flex-start", height: 40 }}
                    onClick={() => {
                      onSendKeyCombo?.(item.combo);
                      onClose();
                    }}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            ) : (
              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                {[
                  { label: t("kuku.navBack"), nav: "back" as const },
                  { label: t("kuku.navHome"), nav: "home" as const },
                  { label: t("kuku.navRecents"), nav: "recents" as const },
                  { label: t("kuku.navRotate"), nav: "rotate" as const },
                  { label: t("kuku.navVolUp"), nav: "vol_up" as const },
                  { label: t("kuku.navVolDown"), nav: "vol_down" as const },
                  { label: t("kuku.navWake"), nav: "wake" as const },
                  { label: t("kuku.navLock"), nav: "lock" as const },
                ].map((item) => (
                  <button
                    key={item.nav}
                    type="button"
                    className="kr-btn"
                    style={{ height: 40 }}
                    onClick={() => {
                      onSendNav(item.nav);
                      onClose();
                    }}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
