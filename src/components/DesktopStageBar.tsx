import { useEffect, useRef, useState } from "react";
import { capturePointerSafe, copyTextSafe, isWebControllerRuntime, remoteApi } from "../api/remote";
import type {
  AccountSessionView,
  BuiltinKeymapSummary,
  ConnectedHostView,
  KeymapProfile,
  PipelineDiagnostics,
  RemoteDisplayModesView,
  RemoteHostUpdateStatus,
  RemoteTargetSummary,
  StreamQualityPreset,
} from "../types/remote";
import {
  formatRemoteHostOtaBytes,
  getRemoteHostOtaStageLabel,
  getRemoteHostOtaTierLabel,
  hasRemoteHostOtaUpdate,
  isRemoteHostOtaActive,
  isRemoteHostOtaDone,
  isRemoteHostOtaError,
} from "../utils/remoteHostOta";
import type { ViewportTransform } from "../utils/kukuDesktopInput";
import {
  STAGE_CUSTOM_SCALE_PRESETS,
  type StageScaleMode,
} from "../utils/stageViewportEngine";
import { localizeRemoteError } from "../utils/errorLocalizer";
import {
  formatCleanPeerAddr,
  formatStageConnectionMode,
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

export interface DesktopStageBarProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  account: AccountSessionView | null;
  singleWindowMode: boolean;
  isFullscreen: boolean;
  onToggleFullscreen: () => void;
  isOneToOneFullscreen?: boolean;
  onToggleOneToOneFullscreen?: () => void;
  activeHost: ConnectedHostView | null;
  activeTarget: RemoteTargetSummary | null;
  isDesktopTarget: boolean;
  isMacTarget: boolean;
  isTargetRunning: boolean;
  switchableTargets: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }>;
  onSelectTarget: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onRefreshHosts?: () => Promise<void> | void;
  onShowToast?: (msg: string) => void;
  onCloseTab: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onBackToDevices: () => void;
  streamStats: { fps: number; w: number; h: number };
  hasFirstFrame: boolean;
  streamStale: boolean;
  sessionTrafficBytes: number;
  liveRttMs: number;
  udpFastActive: boolean;
  activeCodecLabel: string;
  liveSpeedKbps: number;
  autoEquilibriumTier: number;
  pipelineDiag?: PipelineDiagnostics;
  showHudStats: boolean;
  onToggleShowHudStats: () => void;
  qualityPreset: StreamQualityPreset;
  targetFps: number;
  fpsAuto?: boolean;
  customBitrateMbps: number | null;
  onChangeQualityPreset?: (preset: StreamQualityPreset) => void;
  onChangeTargetFps?: (fps: number | null) => void;
  onApplyStreamQuality?: (preset: StreamQualityPreset, customMbps: number | null) => void;
  relativeMouseLocked: boolean;
  onToggleRelativeMouse?: () => void;
  pointerSpeed?: number;
  onChangePointerSpeed?: (speed: number) => void;
  stageScaleMode?: StageScaleMode;
  customPhysicalScale?: number;
  effectivePhysicalScale?: number;
  isStageOverflowing?: boolean;
  onChangeStageScaleMode?: (mode: StageScaleMode) => void;
  onChangeCustomPhysicalScale?: (scale: number) => void;
  handToolActive?: boolean;
  spacePanHeld?: boolean;
  onToggleHandTool?: () => void;
  minimapEnabled?: boolean;
  onToggleMinimap?: () => void;
  toolbarForceRevealed?: boolean;
  viewOnlyMode: boolean;
  onToggleViewOnlyMode?: () => void;
  smartMacWinMap: boolean;
  onToggleSmartMacWinMap?: () => void;
  captureSystemShortcuts?: boolean;
  onToggleCaptureSystemShortcuts?: () => void;
  trackpadGesturePassthrough?: boolean;
  onToggleTrackpadGesturePassthrough?: () => void;
  cssRotated90: boolean | 0 | 90 | -90;
  onToggleRotateScreen?: () => void;
  viewport: ViewportTransform;
  onResetViewport?: () => void;
  gamepadConnected: boolean;
  activeKeymap: KeymapProfile | null;
  presets: BuiltinKeymapSummary[];
  onToggleKeymapMaster?: () => void;
  stickyModifiers: number;
  onToggleStickyModifier?: (bit: number) => void;
  onTapVirtualHidKey?: (usage: number) => void;
  onSendKeyCombo?: (combo: string) => void;
  onSendNav: (
    nav: "back" | "home" | "recents" | "vol_up" | "vol_down" | "rotate" | "wake" | "lock"
  ) => void;
  onStopTarget?: (hostId: string, targetId: string) => void;
  quickTextInput: string;
  setQuickTextInput: (v: string) => void;
  onSendText: () => void;
  autoClipboard: boolean;
  onToggleAutoClipboard?: () => void;
  onPushClipboard: () => void;
  onPullClipboard: () => void;
  onOpenFileTransfer?: () => void;
  remoteAudioEnabled?: boolean;
  onToggleRemoteAudio?: () => void;
  hostMuted: boolean;
  onToggleHostMuted?: () => void;
  blackoutEnabled: boolean;
  onToggleBlackout?: () => void;
  lockHostOnExit: boolean;
  onToggleLockHostOnExit?: () => void;
  fitWindowResolution?: boolean;
  onChangeFitWindowResolution?: (enabled: boolean, restoreHostResolution?: boolean) => void;
  hiDpiOverride?: boolean;
  onChangeHiDpiOverride?: (enabled: boolean) => void;
  savedDisplayResPolicy?: SavedDisplayResolutionPolicy | null;
  displayModesRefreshNonce?: number;
  onRequestDisplayResolution?: (spec: DisplayResolutionRequestSpec) => void;
  onClearDisplayResolutionPolicy?: () => void;
  hostCursorHidden?: boolean;
  onToggleHostCursorHidden?: () => void;
  onTrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  onUntrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  onDisconnectSession?: () => void;
  remoteHostUpdateStatus?: RemoteHostUpdateStatus | null;
  onUpdateRemoteHostUpdateStatus?: (status: RemoteHostUpdateStatus) => void;
}

function formatHms(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const hrs = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  const secs = s % 60;
  return `${String(hrs).padStart(2, "0")}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

function SessionElapsedClock({ activeSessionKey }: { activeSessionKey: string }) {
  const [elapsedSecs, setElapsedSecs] = useState(0);
  const startRef = useRef<number>(Date.now());
  useEffect(() => {
    if (!activeSessionKey) {
      setElapsedSecs(0);
      return;
    }
    startRef.current = Date.now();
    setElapsedSecs(0);
    const id = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      setElapsedSecs(Math.floor((Date.now() - startRef.current) / 1000));
    }, 1000);
    return () => window.clearInterval(id);
  }, [activeSessionKey]);
  return <span className="kr-pro-timer-text">{formatHms(elapsedSecs)}</span>;
}

function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  if (bytes >= 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

function resolveTransportBadge(
  t: (key: string, params?: Record<string, string | number>) => string,
  host: ConnectedHostView,
  udpFastActive: boolean
): { label: string; tooltip: string; tone: "lan" | "p2p" | "udp" | "relay" } {
  return resolveStageTransportBadge(t, host, udpFastActive);
}

function isAllDisplaysTarget(target: RemoteTargetSummary): boolean {
  return target.id.trim().toLowerCase() === "desktop-all";
}

function formatDisplayShortName(
  t: (key: string, params?: Record<string, string | number>) => string,
  target: RemoteTargetSummary
): string {
  if (isAllDisplaysTarget(target)) {
    return t("stage.allDisplaysTab");
  }
  const displayMatch = /^display-(\d+)$/i.exec(target.id.trim());
  if (displayMatch) {
    return t("stage.displayShortLabel", { index: Number(displayMatch[1]) + 1 });
  }
  const nameDisplayMatch = /display\s*(\d+)/i.exec(target.name);
  if (nameDisplayMatch) {
    return t("stage.displayShortLabel", { index: Number(nameDisplayMatch[1]) });
  }
  return target.name;
}

function formatTabTitle(
  t: (key: string, params?: Record<string, string | number>) => string,
  host: ConnectedHostView,
  target: RemoteTargetSummary
): string {
  if (isAllDisplaysTarget(target)) {
    return t("stage.allDisplaysTab");
  }
  const displayMatch = /^display-(\d+)$/i.exec(target.id.trim());
  if (displayMatch) {
    const idx = Number(displayMatch[1]) + 1;
    return t("stage.proDisplayTabLabel", { index: idx, host: host.host_name });
  }
  const nameDisplayMatch = /display\s*(\d+)/i.exec(target.name);
  if (nameDisplayMatch) {
    return t("stage.proDisplayTabLabel", {
      index: Number(nameDisplayMatch[1]),
      host: host.host_name,
    });
  }
  if (target.name.trim() === host.host_name.trim()) {
    return host.host_name;
  }
  return t("stage.proTargetTabLabel", {
    target: target.name,
    host: host.host_name,
  });
}

export function DesktopStageBar(props: DesktopStageBarProps) {
  const {
    t,
    account,
    singleWindowMode,
    isFullscreen,
    onToggleFullscreen,
    isOneToOneFullscreen = false,
    onToggleOneToOneFullscreen,
    activeHost,
    activeTarget,
    isDesktopTarget,
    isMacTarget,
    isTargetRunning,
    switchableTargets,
    onSelectTarget,
    onCloseTab,
    onBackToDevices,
    streamStats,
    hasFirstFrame,
    streamStale,
    sessionTrafficBytes,
    liveRttMs,
    udpFastActive,
    activeCodecLabel,
    liveSpeedKbps,
    autoEquilibriumTier,
    pipelineDiag,
    showHudStats,
    onToggleShowHudStats,
    qualityPreset,
    targetFps,
    fpsAuto = true,
    customBitrateMbps,
    onChangeQualityPreset,
    onChangeTargetFps,
    onApplyStreamQuality,
    relativeMouseLocked,
    onToggleRelativeMouse,
    pointerSpeed = 1.0,
    onChangePointerSpeed,
    stageScaleMode = "adaptive",
    customPhysicalScale = 1.0,
    effectivePhysicalScale = 1.0,
    isStageOverflowing = false,
    onChangeStageScaleMode,
    onChangeCustomPhysicalScale,
    handToolActive = false,
    spacePanHeld = false,
    onToggleHandTool,
    minimapEnabled = true,
    onToggleMinimap,
    toolbarForceRevealed = false,
    viewOnlyMode,
    onToggleViewOnlyMode,
    smartMacWinMap,
    onToggleSmartMacWinMap,
    captureSystemShortcuts = true,
    onToggleCaptureSystemShortcuts,
    trackpadGesturePassthrough = true,
    onToggleTrackpadGesturePassthrough,
    cssRotated90,
    onToggleRotateScreen,
    viewport,
    onResetViewport,
    gamepadConnected,
    activeKeymap,
    onToggleKeymapMaster,
    stickyModifiers,
    onToggleStickyModifier,
    onTapVirtualHidKey,
    onSendKeyCombo,
    onSendNav,
    onStopTarget,
    quickTextInput,
    setQuickTextInput,
    onSendText,
    autoClipboard,
    onToggleAutoClipboard,
    onPushClipboard,
    onPullClipboard,
    onOpenFileTransfer,
    remoteAudioEnabled = true,
    onToggleRemoteAudio,
    hostMuted,
    onToggleHostMuted,
    blackoutEnabled,
    onToggleBlackout,
    lockHostOnExit,
    onToggleLockHostOnExit,
    fitWindowResolution = false,
    onChangeFitWindowResolution,
    hiDpiOverride,
    onChangeHiDpiOverride,
    savedDisplayResPolicy = null,
    displayModesRefreshNonce = 0,
    onRequestDisplayResolution,
    onClearDisplayResolutionPolicy,
    hostCursorHidden = false,
    onToggleHostCursorHidden,
    onTrackVirtualDisplay,
    onUntrackVirtualDisplay,
    onDisconnectSession,
    onRefreshHosts,
    onShowToast,
    remoteHostUpdateStatus = null,
    onUpdateRemoteHostUpdateStatus,
  } = props;

  const [openMenu, setOpenMenu] = useState<"none" | "switcher" | "signal" | "scale" | "control">(
    "none"
  );
  const [checkingHostOta, setCheckingHostOta] = useState(false);
  const [triggeringHostOta, setTriggeringHostOta] = useState(false);
  const [virtualDispBusy, setVirtualDispBusy] = useState(false);
  const [virtualKeysOpen, setVirtualKeysOpen] = useState(false);
  const [hoverTopFullscreen, setHoverTopFullscreen] = useState(false);
  const rttHistoryRef = useRef<number[]>([]);
  const [copiedTelem, setCopiedTelem] = useState(false);
  const [viewBarHidden, setViewBarHidden] = useState(false);
  const [displayModesInfo, setDisplayModesInfo] = useState<RemoteDisplayModesView | null>(null);
  const [switchingDisplayRes, setSwitchingDisplayRes] = useState(false);
  const [virtualDispHiDpi, setVirtualDispHiDpi] = useState<boolean>(() =>
    shouldAutoEnableHiDpi(isMacTarget)
  );
  const [virtualDispHiDpiTouched, setVirtualDispHiDpiTouched] = useState(false);
  const [floatingBallEnabled, setFloatingBallEnabled] = useState(false);
  const [floatingBallExpanded, setFloatingBallExpanded] = useState(false);
  const [fbPos, setFbPos] = useState<{ right: number; top: number }>({ right: 18, top: 88 });
  const fbDragRef = useRef<{
    active: boolean;
    moved: boolean;
    startX: number;
    startY: number;
    startRight: number;
    startTop: number;
  }>({ active: false, moved: false, startX: 0, startY: 0, startRight: 18, startTop: 88 });
  const sessionStartRef = useRef<number>(Date.now());
  const rootRef = useRef<HTMLDivElement | null>(null);

  const isMacClient =
    typeof navigator !== "undefined" && /macintosh|mac os x/i.test(navigator.userAgent);
  const macTrafficLightInset = singleWindowMode && isMacClient && !isFullscreen ? 76 : 10;

  const activeSessionKey =
    activeHost && activeTarget && activeHost.connected
      ? `${activeHost.host_id}::${activeTarget.id}`
      : "";

  useEffect(() => {
    sessionStartRef.current = Date.now();
    rttHistoryRef.current = [];
  }, [activeSessionKey]);

  useEffect(() => {
    const r = liveRttMs > 0 ? Math.round(liveRttMs) : activeHost?.rtt_ms || 0;
    if (r <= 0 || !activeHost?.connected) return;
    const hist = rttHistoryRef.current;
    if (hist.length >= 240) {
      hist.shift();
    }
    hist.push(r);
  }, [liveRttMs, activeHost?.rtt_ms, activeHost?.connected]);

  useEffect(() => {
    if (!viewOnlyMode) {
      setViewBarHidden(false);
    }
  }, [viewOnlyMode]);

  useEffect(() => {
    if (!virtualDispHiDpiTouched) {
      setVirtualDispHiDpi(shouldAutoEnableHiDpi(isMacTarget));
    }
  }, [isMacTarget, virtualDispHiDpiTouched]);

  useEffect(() => {
    if (
      (openMenu !== "control" && openMenu !== "scale" && openMenu !== "switcher") ||
      !isDesktopTarget ||
      !activeHost?.connected ||
      !activeTarget
    ) {
      return;
    }
    let cancelled = false;
    void remoteApi
      .listRemoteDisplayModes(activeHost.host_id, activeTarget.id)
      .then((info) => {
        if (!cancelled) setDisplayModesInfo(info);
      })
      .catch(() => {
        if (cancelled) return;
        const [cw, ch] = activeTarget.resolution;
        const std: Array<[number, number]> = [
          [3840, 2160],
          [2560, 1440],
          [1920, 1200],
          [1920, 1080],
          [1600, 900],
          [1366, 768],
          [1280, 720],
        ];
        const merged = [[cw, ch] as [number, number], ...std].filter(
          ([w, h], idx, arr) =>
            w <= cw &&
            h <= ch &&
            arr.findIndex(([x, y]) => x === w && y === h) === idx
        );
        setDisplayModesInfo({
          target_id: activeTarget.id,
          current: [cw, ch],
          original: [cw, ch],
          modes: merged.map(([w, h]) => ({
            width: w,
            height: h,
            is_native: w === cw && h === ch,
          })),
          current_hi_dpi: shouldAutoEnableHiDpi(isMacTarget),
          supports_hi_dpi: isMacTarget,
        });
      });
    return () => {
      cancelled = true;
    };
  }, [
    openMenu,
    isDesktopTarget,
    isMacTarget,
    activeHost?.host_id,
    activeHost?.connected,
    activeTarget?.id,
    activeTarget?.resolution[0],
    activeTarget?.resolution[1],
    displayModesRefreshNonce,
  ]);

  const effectiveHiDpiEnabled =
    displayModesInfo?.current_hi_dpi !== undefined
      ? Boolean(displayModesInfo.current_hi_dpi)
      : hiDpiOverride ?? shouldAutoEnableHiDpi(isMacTarget);
  const canToggleHostHiDpi = Boolean(
    isDesktopTarget &&
      activeTarget &&
      (displayModesInfo == null ||
        displayModesInfo.supports_hi_dpi !== false ||
        isMacTarget ||
        activeTarget.capabilities.desktop?.is_virtual)
  );

  const handleToggleHostHiDpi = () => {
    if (!activeHost || !activeTarget || switchingDisplayRes || !isTargetRunning) return;
    const nextHiDpi = !effectiveHiDpiEnabled;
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
      .then(() => remoteApi.listRemoteDisplayModes(activeHost.host_id, activeTarget.id).catch(() => null))
      .then((fresh) => {
        if (fresh) setDisplayModesInfo(fresh);
        const applied = fresh?.current ?? [reqW, reqH];
        onShowToast?.(
          t(nextHiDpi ? "stage.hiDpiEnabledToast" : "stage.hiDpiDisabledToast", {
            res: `${applied[0]}×${applied[1]}`,
          })
        );
        void remoteApi.refreshHostTargets(activeHost.host_id).catch(() => {});
        void remoteApi.requestRemoteKeyframe(activeHost.host_id).catch(() => {});
      })
      .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
      .finally(() => setSwitchingDisplayRes(false));
  };

  const handleToggleFitWindowResolution = () => {
    if (!activeHost || !activeTarget || switchingDisplayRes || !isTargetRunning) return;
    const nextEnabled = !fitWindowResolution;
    if (nextEnabled) {
      if (onRequestDisplayResolution) {
        setOpenMenu("none");
        onRequestDisplayResolution({
          kind: "fit_window",
          width: 0,
          height: 0,
          hiDpi: null,
        });
        return;
      }
      onResetViewport?.();
      if (stageScaleMode !== "adaptive") {
        onChangeStageScaleMode?.("adaptive");
      }
      onChangeFitWindowResolution?.(true, false);
      const cur = displayModesInfo?.current ?? activeTarget.resolution;
      onShowToast?.(
        t("stage.proHostDisplayResFitWindowToast", {
          res: `${cur[0]}×${cur[1]}`,
        })
      );
    } else if (
      onRequestDisplayResolution &&
      savedDisplayResPolicy?.scope === "on_connect" &&
      savedDisplayResPolicy.kind === "fit_window"
    ) {
      const orig = displayModesInfo?.original ?? activeTarget.resolution;
      setOpenMenu("none");
      onRequestDisplayResolution({
        kind: "restore",
        width: 0,
        height: 0,
        hiDpi: null,
        displayLabel: t("stage.proHostDisplayResRestore", { w: orig[0], h: orig[1] }),
      });
    } else {
      onChangeFitWindowResolution?.(false, true);
    }
  };

  const handleSelectHostDisplayRes = (rawVal: string) => {
    if (!activeHost || !activeTarget || switchingDisplayRes) return;
    if (rawVal === "fit_window") {
      if (onRequestDisplayResolution) {
        setOpenMenu("none");
        onRequestDisplayResolution({
          kind: "fit_window",
          width: 0,
          height: 0,
          hiDpi: null,
        });
        return;
      }
      onResetViewport?.();
      if (stageScaleMode !== "adaptive") {
        onChangeStageScaleMode?.("adaptive");
      }
      onChangeFitWindowResolution?.(true, false);
      const cur = displayModesInfo?.current ?? activeTarget.resolution;
      onShowToast?.(
        t("stage.proHostDisplayResFitWindowToast", {
          res: `${cur[0]}×${cur[1]}`,
        })
      );
      return;
    }
    let reqW = 0;
    let reqH = 0;
    if (rawVal !== "restore") {
      const parts = rawVal.split("x").map(Number);
      if (parts.length === 2 && parts[0] > 0 && parts[1] > 0) {
        reqW = parts[0];
        reqH = parts[1];
      } else {
        return;
      }
    }
    const reqHiDpi =
      rawVal === "restore"
        ? null
        : hiDpiOverride ?? (effectiveHiDpiEnabled ? true : null);
    if (onRequestDisplayResolution) {
      const orig = displayModesInfo?.original ?? activeTarget.resolution;
      setOpenMenu("none");
      onRequestDisplayResolution(
        rawVal === "restore"
          ? {
              kind: "restore",
              width: 0,
              height: 0,
              hiDpi: null,
              displayLabel: t("stage.proHostDisplayResRestore", { w: orig[0], h: orig[1] }),
            }
          : {
              kind: "fixed",
              width: reqW,
              height: reqH,
              hiDpi: reqHiDpi,
              displayLabel: `${reqW}×${reqH}${reqHiDpi ? " (HiDPI)" : ""}`,
            }
      );
      return;
    }
    if (fitWindowResolution) {
      onChangeFitWindowResolution?.(false);
    }
    setSwitchingDisplayRes(true);
    void remoteApi
      .setRemoteDisplayResolution(activeHost.host_id, activeTarget.id, reqW, reqH, reqHiDpi)
      .then(() => remoteApi.listRemoteDisplayModes(activeHost.host_id, activeTarget.id).catch(() => null))
      .then((fresh) => {
        if (fresh) setDisplayModesInfo(fresh);
        const applied = fresh?.current ?? (reqW > 0 && reqH > 0 ? [reqW, reqH] : activeTarget.resolution);
        onShowToast?.(
          rawVal === "restore"
            ? t("stage.proHostDisplayResRestoredToast", {
                res: `${applied[0]}×${applied[1]}`,
              })
            : t("stage.proHostDisplayResAppliedToast", {
                res: `${applied[0]}×${applied[1]}`,
              })
        );
        void remoteApi.refreshHostTargets(activeHost.host_id).catch(() => {});
      })
      .catch(() => {
        // Fallback for older hosts: lock stream spatial ceiling to match requested resolution
        const shortEdge = reqW > 0 && reqH > 0 ? Math.min(reqW, reqH) : null;
        void remoteApi
          .setRemoteStreamQuality(
            activeHost.host_id,
            activeTarget.id,
            shortEdge ? "ultra" : "auto",
            targetFps,
            shortEdge,
            customBitrateMbps != null ? Math.round(customBitrateMbps * 1000) : null
          )
          .catch(() => {});
      })
      .finally(() => setSwitchingDisplayRes(false));
  };

  useEffect(() => {
    if (relativeMouseLocked) {
      setOpenMenu("none");
      setHoverTopFullscreen(false);
      setFloatingBallExpanded(false);
    }
  }, [relativeMouseLocked]);

  useEffect(() => {
    if (openMenu === "none") return;
    const onPointerDown = (ev: PointerEvent) => {
      const target = ev.target as Node | null;
      if (rootRef.current && target && !rootRef.current.contains(target)) {
        setOpenMenu("none");
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !relativeMouseLocked) {
        setOpenMenu("none");
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [openMenu, relativeMouseLocked]);

  const tabs: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }> = (() => {
    if (!activeHost) return [];
    if (activeHost.targets.length > 0) {
      const mapped = activeHost.targets.map((target) => ({ host: activeHost, target }));
      if (activeTarget && !activeHost.targets.some((tg) => tg.id === activeTarget.id)) {
        return [...mapped, { host: activeHost, target: activeTarget }];
      }
      return mapped;
    }
    if (activeTarget) return [{ host: activeHost, target: activeTarget }];
    return [];
  })();

  const controllerLabel = account?.signed_in
    ? account.display_name || account.email?.split("@")[0] || "KuKu"
    : "KuKu";

  const effRtt = liveRttMs > 0 ? Math.round(liveRttMs) : activeHost?.rtt_ms || 0;
  const rttSamples = rttHistoryRef.current;
  const avgRtt =
    rttSamples.length > 0
      ? Math.round(rttSamples.reduce((acc, v) => acc + v, 0) / rttSamples.length)
      : effRtt;
  const maxRtt = rttSamples.reduce((m, v) => (v > m ? v : m), effRtt);
  const isNetworkLagging = Boolean(
    activeHost?.connected &&
      hasFirstFrame &&
      (streamStale ||
        effRtt > 120 ||
        autoEquilibriumTier >= 3 ||
        pipelineDiag?.sessionState === "degraded")
  );
  // KuKu Pro 3-tier network state (`color-connect-state-high/mid/low`: <50ms #33DD36, 50-120ms #D1D100, >120ms #E63E2A)
  const signalBars: 1 | 2 | 3 =
    !activeHost?.connected || streamStale || effRtt > 120 || autoEquilibriumTier >= 4
      ? 1
      : isNetworkLagging || effRtt >= 50 || autoEquilibriumTier >= 2
      ? 2
      : 3;
  const signalColor =
    signalBars === 1 ? "#E63E2A" : signalBars === 2 ? "#D97706" : "#33DD36";

  const speedBytesKB = liveSpeedKbps / 8;
  const liveSpeedText =
    speedBytesKB < 0.5
      ? t("stage.idleZeroSpeed")
      : speedBytesKB >= 1024
      ? `${(speedBytesKB / 1024).toFixed(2)} MB/s`
      : `${Math.max(1, Math.round(speedBytesKB))} KB/s`;

  const barVisibleInFullscreen =
    !isFullscreen ||
    hoverTopFullscreen ||
    openMenu !== "none" ||
    Boolean(toolbarForceRevealed);

  const applyPreset = (preset: StreamQualityPreset) => {
    if (onApplyStreamQuality) {
      onApplyStreamQuality(preset, customBitrateMbps);
    } else {
      onChangeQualityPreset?.(preset);
    }
  };

  const qualityBadgeLabel =
    qualityPreset === "original"
      ? t("stage.proQualityOriginalShort")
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
      : t("stage.proQualityAutoShort");

  const isWebRuntime = isWebControllerRuntime();
  const hostMonitors = activeHost?.targets ?? [];
  const individualHostMonitors = hostMonitors.filter((m) => !isAllDisplaysTarget(m));
  const canOpenMultiDisplayWindows =
    !isWebRuntime && isDesktopTarget && Boolean(activeHost) && individualHostMonitors.length >= 2;
  const activeMonitorIndex = activeTarget
    ? Math.max(
        0,
        hostMonitors.findIndex((m) => m.id === activeTarget.id)
      )
    : 0;
  const activeIndividualIndex = activeTarget
    ? individualHostMonitors.findIndex((m) => m.id === activeTarget.id)
    : -1;

  const handleOpenDisplayInDedicatedWindow = (
    host: ConnectedHostView,
    target: RemoteTargetSummary
  ) => {
    const targetLabel = formatDisplayShortName(t, target);
    void remoteApi
      .openVmRemoteWindow(
        host.host_id,
        target.id,
        `${host.host_name} · ${targetLabel}`,
        undefined,
        undefined,
        true
      )
      .catch((err) => onShowToast?.(localizeRemoteError(err, t)));
  };

  const handleOpenAllDisplaysInSeparateWindows = () => {
    if (!activeHost || individualHostMonitors.length < 2) return;
    setOpenMenu("none");
    const primaryInCurrentWindow =
      activeTarget && !isAllDisplaysTarget(activeTarget)
        ? activeTarget
        : individualHostMonitors[0];
    if (primaryInCurrentWindow && activeTarget?.id !== primaryInCurrentWindow.id) {
      onSelectTarget(activeHost, primaryInCurrentWindow);
    }
    for (const disp of individualHostMonitors) {
      if (primaryInCurrentWindow && disp.id === primaryInCurrentWindow.id) continue;
      handleOpenDisplayInDedicatedWindow(activeHost, disp);
    }
  };

  const handleCycleMonitor = () => {
    if (!activeHost || hostMonitors.length <= 1) return;
    const next = hostMonitors[(activeMonitorIndex + 1) % hostMonitors.length];
    if (next) {
      onSelectTarget(activeHost, next);
    }
  };

  const handleCreateVirtualDisplay = (w: number, h: number, hz: number, hiDpi = virtualDispHiDpi) => {
    if (!activeHost || virtualDispBusy) return;
    const beforeIds = new Set(activeHost.targets.map((tg) => tg.id));
    setVirtualDispBusy(true);
    void remoteApi
      .createRemoteVirtualDisplay(activeHost.host_id, w, h, hz, hiDpi, null)
      .then(async (updatedTargets) => {
        await onRefreshHosts?.();
        const newest =
          updatedTargets.find((tg) => !beforeIds.has(tg.id) && tg.capabilities.desktop?.is_virtual) ??
          [...updatedTargets].reverse().find((tg) => tg.capabilities.desktop?.is_virtual) ??
          updatedTargets[updatedTargets.length - 1];
        if (newest) {
          onTrackVirtualDisplay?.(activeHost.host_id, newest.id);
          onSelectTarget({ ...activeHost, targets: updatedTargets }, newest);
        }
        onShowToast?.(t("stage.virtualDisplayCreatedToast", { w, h, hz }));
      })
      .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
      .finally(() => setVirtualDispBusy(false));
  };

  const handleRemoveVirtualDisplay = (targetId: string) => {
    if (!activeHost || virtualDispBusy) return;
    setVirtualDispBusy(true);
    void remoteApi
      .removeRemoteVirtualDisplay(activeHost.host_id, targetId)
      .then(async (updatedTargets) => {
        onUntrackVirtualDisplay?.(activeHost.host_id, targetId);
        await onRefreshHosts?.();
        if (activeTarget?.id === targetId && updatedTargets[0]) {
          onSelectTarget({ ...activeHost, targets: updatedTargets }, updatedTargets[0]);
        }
        onShowToast?.(t("stage.virtualDisplayRemovedToast"));
      })
      .catch((err) => onShowToast?.(localizeRemoteError(err, t)))
      .finally(() => setVirtualDispBusy(false));
  };

  useEffect(() => {
    if (!activeHost || hostMonitors.length <= 1) return;
    const onShortcut = (ev: KeyboardEvent) => {
      if (ev.defaultPrevented) return;
      if (
        ev.ctrlKey &&
        ev.altKey &&
        !ev.metaKey &&
        !ev.shiftKey &&
        (ev.code === "KeyM" || ev.key === "m" || ev.key === "M")
      ) {
        ev.preventDefault();
        const next = hostMonitors[(activeMonitorIndex + 1) % hostMonitors.length];
        if (next) onSelectTarget(activeHost, next);
      }
    };
    window.addEventListener("keydown", onShortcut);
    return () => window.removeEventListener("keydown", onShortcut);
  }, [activeHost, hostMonitors, activeMonitorIndex, onSelectTarget]);

  const transportBadge = activeHost ? resolveTransportBadge(t, activeHost, udpFastActive) : null;
  const liveResW = streamStats.w || activeTarget?.resolution[0] || 0;
  const liveResH = streamStats.h || activeTarget?.resolution[1] || 0;
  const liveFpsVal = streamStale ? 0 : streamStats.fps;

  const blurToolbarButtonOnMouseClick = (e: React.MouseEvent<HTMLElement>) => {
    if (e.detail > 0) {
      const btn = (e.target as HTMLElement | null)?.closest("button");
      if (btn instanceof HTMLElement) {
        btn.blur();
      }
    }
  };

  return (
    <>
      {isFullscreen && !relativeMouseLocked && !barVisibleInFullscreen && (
        <div
          onMouseEnter={() => setHoverTopFullscreen(true)}
          style={{
            position: "fixed",
            top: 0,
            left: 0,
            right: 0,
            height: 7,
            zIndex: 74,
            background: "transparent",
          }}
        />
      )}

      <div
        ref={rootRef}
        className={`kr-pro-stage-bar-wrap${isFullscreen ? " is-fullscreen" : ""}${
          barVisibleInFullscreen ? " is-visible" : ""
        }`}
        style={
          relativeMouseLocked
            ? { pointerEvents: "none", cursor: "none" }
            : undefined
        }
        onClickCapture={blurToolbarButtonOnMouseClick}
        onMouseEnter={() => {
          if (isFullscreen && !relativeMouseLocked) setHoverTopFullscreen(true);
        }}
        onMouseLeave={() => {
          if (isFullscreen && openMenu === "none") {
            setHoverTopFullscreen(false);
          }
        }}
      >
        <header
          className="kr-pro-topbar"
          style={{ paddingLeft: macTrafficLightInset }}
          data-tauri-drag-region={relativeMouseLocked ? undefined : true}
        >
          {/* Left: Controller / Back badge + Browser-style Display Tabs + `+` + Signal & Timer */}
          <div className="kr-pro-topbar-left">
            <button
              type="button"
              className="kr-pro-user-chip"
              title={t("stage.proBackToDevicesTitle")}
              onClick={onBackToDevices}
            >
              {!singleWindowMode && (
                <svg
                  width="13"
                  height="13"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <polyline points="15 18 9 12 15 6" />
                </svg>
              )}
              <span className="kr-pro-user-chip-text">{controllerLabel}</span>
              <span className="kr-pro-brand-dot" aria-hidden="true">
                <svg width="11" height="11" viewBox="0 0 24 24" fill="currentColor">
                  <path d="M13 2L4 14h6l-1 8 9-12h-6l1-8z" />
                </svg>
              </span>
            </button>

            {/* Browser-style Display Tabs */}
            <div className="kr-pro-tabs-track" role="tablist">
              {tabs.map(({ host, target }) => {
                const isSelected =
                  activeHost?.host_id === host.host_id && activeTarget?.id === target.id;
                const tabDesktop = Boolean(
                  target.capabilities.desktop ||
                    target.capabilities.node_kind === "windows_desktop" ||
                    target.capabilities.node_kind === "mac_os_desktop" ||
                    target.capabilities.node_kind === "linux_desktop"
                );
                const isVirtualDisplay = Boolean(target.capabilities.desktop?.is_virtual);
                const isRemovableVirtualTab = isVirtualDisplay && tabs.length > 1;
                const isSingleSessionTab = tabs.length === 1;
                const showTabClose = isSingleSessionTab || isRemovableVirtualTab;
                const showTabPopout =
                  canOpenMultiDisplayWindows &&
                  !isSelected &&
                  activeHost?.host_id === host.host_id &&
                  !isAllDisplaysTarget(target);
                const closeTitle = isRemovableVirtualTab
                  ? t("stage.removeVirtualDisplayBtn")
                  : t("stage.proCloseTabTitle");
                return (
                  <div
                    key={`${host.host_id}:${target.id}`}
                    role="tab"
                    aria-selected={isSelected}
                    className={`kr-pro-tab${isSelected ? " active" : ""}`}
                    style={!showTabClose && !showTabPopout ? { paddingRight: 9 } : undefined}
                  >
                    <button
                      type="button"
                      className="kr-pro-tab-main"
                      onClick={() => onSelectTarget(host, target)}
                    >
                      {tabDesktop ? (
                        <svg
                          width="13"
                          height="13"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          style={{ flexShrink: 0, opacity: 0.78 }}
                        >
                          <rect x="2.5" y="4" width="19" height="13" rx="2" />
                          <line x1="8" y1="20" x2="16" y2="20" />
                          <line x1="12" y1="17" x2="12" y2="20" />
                        </svg>
                      ) : (
                        <svg
                          width="13"
                          height="13"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="1.8"
                          strokeLinecap="round"
                          strokeLinejoin="round"
                          style={{ flexShrink: 0, opacity: 0.78 }}
                        >
                          <rect x="6" y="2.5" width="12" height="19" rx="2.2" />
                          <line x1="10" y1="18.5" x2="14" y2="18.5" />
                        </svg>
                      )}
                      <span className="kr-pro-tab-title">
                        {formatTabTitle(t, host, target)}
                      </span>
                    </button>
                    {showTabPopout && (
                      <button
                        type="button"
                        className="kr-pro-tab-close"
                        title={t("stage.openDisplayInNewWindowTitle")}
                        aria-label={t("stage.openDisplayInNewWindowTitle")}
                        onClick={(e) => {
                          e.stopPropagation();
                          handleOpenDisplayInDedicatedWindow(host, target);
                        }}
                      >
                        <span style={{ fontSize: 10.5, lineHeight: 1, fontWeight: 700 }}>↗</span>
                      </button>
                    )}
                    {showTabClose && (
                      <button
                        type="button"
                        className="kr-pro-tab-close"
                        disabled={isRemovableVirtualTab ? virtualDispBusy : undefined}
                        title={closeTitle}
                        aria-label={closeTitle}
                        onClick={(e) => {
                          e.stopPropagation();
                          if (isRemovableVirtualTab) {
                            handleRemoveVirtualDisplay(target.id);
                          } else {
                            onCloseTab(host, target);
                          }
                        }}
                      >
                        <svg
                          width="11"
                          height="11"
                          viewBox="0 0 24 24"
                          fill="none"
                          stroke="currentColor"
                          strokeWidth="2.2"
                          strokeLinecap="round"
                        >
                          <line x1="6" y1="6" x2="18" y2="18" />
                          <line x1="18" y1="6" x2="6" y2="18" />
                        </svg>
                      </button>
                    )}
                  </div>
                );
              })}
            </div>

            {/* 1-Click Quick Monitor Cycle Pill (Ctrl+Alt+M) + Switcher */}
            {activeHost && hostMonitors.length > 1 && (
              <button
                type="button"
                className="kr-pro-badge-pill accent"
                title={t("stage.quickSwitchMonitorHint")}
                onClick={handleCycleMonitor}
                style={{ flexShrink: 0, gap: 4 }}
              >
                <span>
                  {activeTarget && isAllDisplaysTarget(activeTarget)
                    ? t("stage.allDisplaysTab")
                    : t("stage.quickMonitorPill", {
                        cur:
                          activeIndividualIndex >= 0
                            ? activeIndividualIndex + 1
                            : activeMonitorIndex + 1,
                        total:
                          individualHostMonitors.length > 0
                            ? individualHostMonitors.length
                            : hostMonitors.length,
                      })}
                </span>
                <span>⟳</span>
              </button>
            )}

            {/* `+` Switch Display / Device Button */}
            <div style={{ position: "relative", display: "flex", alignItems: "center" }}>
              <button
                type="button"
                className={`kr-pro-icon-btn${openMenu === "switcher" ? " active" : ""}`}
                title={t("stage.proSwitchTargetTitle")}
                aria-label={t("stage.proSwitchTargetTitle")}
                onClick={() =>
                  setOpenMenu((prev) => (prev === "switcher" ? "none" : "switcher"))
                }
              >
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                >
                  <line x1="12" y1="5" x2="12" y2="19" />
                  <line x1="5" y1="12" x2="19" y2="12" />
                </svg>
              </button>

              {openMenu === "switcher" && (
                <div className="kr-pro-popover" style={{ left: 0, top: 34, minWidth: 268 }}>
                  <div className="kr-pro-popover-section-title">
                    {t("stage.proSwitchTargetTitle")}
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
                    {switchableTargets.map(({ host, target }) => {
                      const active =
                        activeHost?.host_id === host.host_id && activeTarget?.id === target.id;
                      const isVirt = Boolean(target.capabilities.desktop?.is_virtual);
                      const canPopoutRow =
                        canOpenMultiDisplayWindows &&
                        activeHost?.host_id === host.host_id &&
                        !isAllDisplaysTarget(target) &&
                        !active;
                      return (
                        <div
                          key={`${host.host_id}:${target.id}`}
                          style={{ display: "flex", alignItems: "center", gap: 4 }}
                        >
                          <button
                            type="button"
                            className={`kr-pro-menu-item${active ? " active" : ""}`}
                            style={{ flex: 1, minWidth: 0 }}
                            onClick={() => {
                              onSelectTarget(host, target);
                              setOpenMenu("none");
                            }}
                          >
                            <span
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                              }}
                            >
                              {formatTabTitle(t, host, target)}
                            </span>
                            <span style={{ fontSize: 11, opacity: 0.72, flexShrink: 0 }}>
                              {active
                                ? "✓"
                                : `${target.resolution[0]}×${target.resolution[1]}`}
                            </span>
                          </button>
                          {canPopoutRow && (
                            <button
                              type="button"
                              className="kr-btn"
                              title={t("stage.openDisplayInNewWindowTitle")}
                              aria-label={t("stage.openDisplayInNewWindowTitle")}
                              style={{ height: 26, minHeight: 26, padding: "0 7px", fontSize: 11.5, flexShrink: 0 }}
                              onClick={() => {
                                handleOpenDisplayInDedicatedWindow(host, target);
                                setOpenMenu("none");
                              }}
                            >
                              ↗
                            </button>
                          )}
                          {isVirt && activeHost?.host_id === host.host_id && (
                            <button
                              type="button"
                              className="kr-btn"
                              disabled={virtualDispBusy}
                              title={t("stage.removeVirtualDisplayBtn")}
                              style={{ height: 26, minHeight: 26, padding: "0 7px", fontSize: 11 }}
                              onClick={() => handleRemoveVirtualDisplay(target.id)}
                            >
                              ✕
                            </button>
                          )}
                        </div>
                      );
                    })}
                    {canOpenMultiDisplayWindows && (
                      <button
                        type="button"
                        className="kr-btn primary"
                        style={{ height: 29, minHeight: 29, fontSize: 11.5, width: "100%", marginTop: 3 }}
                        onClick={handleOpenAllDisplaysInSeparateWindows}
                      >
                        <span>{t("stage.openAllDisplaysMultiWindowBtn")}</span>
                      </button>
                    )}
                    {isDesktopTarget &&
                      activeHost &&
                      activeTarget?.capabilities.desktop?.supports_virtual_display !== false && (
                      <>
                        <div className="kr-pro-divider" />
                        <div
                          className="kr-pro-popover-section-title"
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                          }}
                        >
                          <span>{t("stage.virtualDisplaySectionTitle")}</span>
                          <button
                            type="button"
                            className={`kr-pro-mini-toggle${virtualDispHiDpi ? " active" : ""}`}
                            title={t("stage.hiDpiToggleLabel")}
                            onClick={() => {
                              setVirtualDispHiDpiTouched(true);
                              setVirtualDispHiDpi((v) => !v);
                            }}
                          >
                            {t("stage.virtualDisplayHiDpiToggle")} {virtualDispHiDpi ? "ON" : "OFF"}
                          </button>
                        </div>
                        <button
                          type="button"
                          className={`kr-btn ${activeTarget?.capabilities.desktop?.is_virtual ? "danger" : "primary"}`}
                          disabled={virtualDispBusy}
                          style={{ height: 29, minHeight: 29, fontSize: 11.5, width: "100%", marginBottom: 4 }}
                          onClick={() => {
                            if (activeTarget?.capabilities.desktop?.is_virtual) {
                              handleRemoveVirtualDisplay(activeTarget.id);
                            } else {
                              const matched = computeMatchedSecondDisplayResolution(isMacTarget);
                              handleCreateVirtualDisplay(
                                matched.width,
                                matched.height,
                                60,
                                virtualDispHiDpi
                              );
                            }
                          }}
                        >
                          {activeTarget?.capabilities.desktop?.is_virtual
                            ? t("secondDisplay.oneTapDisableBtn")
                            : t("secondDisplay.oneTapEnableBtn")}
                        </button>
                        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 5 }}>
                          <button
                            type="button"
                            className="kr-btn"
                            disabled={virtualDispBusy}
                            style={{ height: 27, minHeight: 27, padding: "0 6px", fontSize: 11 }}
                            onClick={() => handleCreateVirtualDisplay(1920, 1080, 60, virtualDispHiDpi)}
                          >
                            + 1080p
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            disabled={virtualDispBusy}
                            style={{ height: 27, minHeight: 27, padding: "0 6px", fontSize: 11 }}
                            onClick={() => handleCreateVirtualDisplay(2560, 1440, 144, virtualDispHiDpi)}
                          >
                            + 2K 144Hz
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            disabled={virtualDispBusy}
                            style={{ height: 27, minHeight: 27, padding: "0 6px", fontSize: 11 }}
                            onClick={() => handleCreateVirtualDisplay(3840, 2160, 60, virtualDispHiDpi)}
                          >
                            + 4K
                          </button>
                        </div>
                      </>
                    )}
                    <div className="kr-pro-divider" />
                    <button
                      type="button"
                      className="kr-pro-menu-item"
                      onClick={() => {
                        setOpenMenu("none");
                        onBackToDevices();
                      }}
                    >
                      <span>{t("stage.proOpenDeviceManager")}</span>
                      <span style={{ opacity: 0.6 }}>↗</span>
                    </button>
                  </div>
                </div>
              )}
            </div>

            {/* Live Transport Badge + FPS + RTT + Resolution + Elapsed Timer */}
            {activeHost && activeTarget && transportBadge && (
              <div style={{ position: "relative", display: "flex", alignItems: "center", flexShrink: 0 }}>
                <button
                  type="button"
                  className={`kr-pro-signal-btn${openMenu === "signal" ? " active" : ""}`}
                  title={`${t("kuku.signalPopupTitle")} · ${transportBadge.tooltip}`}
                  onClick={() =>
                    setOpenMenu((prev) => (prev === "signal" ? "none" : "signal"))
                  }
                >
                  <svg width="13" height="12" viewBox="0 0 15 13" aria-hidden="true" style={{ flexShrink: 0 }}>
                    <rect
                      x="1"
                      y="8"
                      width="2.8"
                      height="4"
                      rx="0.9"
                      fill={signalColor}
                    />
                    <rect
                      x="5.8"
                      y="4.8"
                      width="2.8"
                      height="7.2"
                      rx="0.9"
                      fill={signalBars >= 2 ? signalColor : "rgba(148,163,184,0.38)"}
                    />
                    <rect
                      x="10.6"
                      y="1.5"
                      width="2.8"
                      height="10.5"
                      rx="0.9"
                      fill={signalBars >= 3 ? signalColor : "rgba(148,163,184,0.38)"}
                    />
                  </svg>
                  <span
                    className={`kr-pro-transport-chip ${transportBadge.tone}`}
                    title={transportBadge.tooltip}
                  >
                    {transportBadge.label}
                  </span>
                  {activeHost.connected && (
                    <span className="kr-pro-hud-inline">
                      <span
                        className="kr-pro-hud-metric"
                        title={t("stage.hudFpsTooltip", {
                          fps: liveFpsVal,
                          target: targetFps,
                        })}
                      >
                        {streamStale ? "0 FPS" : liveFpsVal > 0 ? `${liveFpsVal} FPS` : "LIVE"}
                      </span>
                      <span className="kr-pro-hud-sep">·</span>
                      <span
                        className="kr-pro-hud-metric"
                        style={{ color: signalBars === 1 ? "#ef4444" : undefined }}
                        title={t("stage.hudRttTooltip", {
                          rtt: effRtt || 1,
                        })}
                      >
                        {effRtt > 0 ? `${effRtt}ms` : "1ms"}
                      </span>
                      {liveResW > 0 && liveResH > 0 && (
                        <>
                          <span className="kr-pro-hud-sep">·</span>
                          <span
                            className="kr-pro-hud-metric kr-pro-hud-res"
                            title={t("stage.hudResTooltip", {
                              w: liveResW,
                              h: liveResH,
                              preset: qualityBadgeLabel,
                            })}
                          >
                            {liveResW}×{liveResH}
                          </span>
                        </>
                      )}
                      {showHudStats && liveSpeedKbps > 1 && (
                        <span className="kr-pro-hud-speed">· {liveSpeedText}</span>
                      )}
                    </span>
                  )}
                  <span className="kr-pro-timer-wrap">
                    <SessionElapsedClock activeSessionKey={activeSessionKey} />
                  </span>
                </button>

                {openMenu === "signal" && (
                  <div className="kr-pro-popover" style={{ left: 0, top: 34, width: 320 }}>
                    <div
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        marginBottom: 8,
                      }}
                    >
                      <span style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
                        {t("proHome.telemTitle")}
                      </span>
                      <span
                        className={`kr-pro-transport-chip ${transportBadge.tone}`}
                        title={transportBadge.tooltip}
                      >
                        {transportBadge.label}
                      </span>
                    </div>

                    <div className="kr-pro-state-table">
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemLatency")}</span>
                        <strong style={{ color: signalColor }}>
                          {t("proHome.telemLatencyDetail", {
                            cur: effRtt || 1,
                            avg: avgRtt || 1,
                            max: maxRtt || 1,
                          })}
                        </strong>
                      </div>
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemFps")}</span>
                        <strong>
                          {streamStale
                            ? "0 fps"
                            : liveFpsVal > 0
                            ? `${liveFpsVal} fps`
                            : `0 / ${targetFps} fps`}
                        </strong>
                      </div>
                      {pipelineDiag && (
                        <div className="kr-pro-state-row">
                          <span>{t("proHome.telemFrameLatency")}</span>
                          <strong>
                            {pipelineDiag.captureMs.toFixed(1)}/{pipelineDiag.encodeMs.toFixed(1)}/
                            {pipelineDiag.pacerMs.toFixed(1)}/{pipelineDiag.decodeMs.toFixed(1)} ms
                          </strong>
                        </div>
                      )}
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemBandwidth")}</span>
                        <strong>
                          {liveSpeedText} ({formatBytesCompact(sessionTrafficBytes)})
                        </strong>
                      </div>
                      <div className="kr-pro-state-row">
                        <span>{t("stage.proResolutionLabel")}</span>
                        <strong>
                          {streamStats.w || activeTarget.resolution[0]}×
                          {streamStats.h || activeTarget.resolution[1]} ({qualityBadgeLabel})
                        </strong>
                      </div>
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemCodec")}</span>
                        <strong>{activeCodecLabel}</strong>
                      </div>
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemEncryption")}</span>
                        <strong>{t("proHome.telemEncryptionVal")}</strong>
                      </div>
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemConnType")}</span>
                        <strong>
                          {formatStageConnectionMode(t, activeHost, udpFastActive)}
                        </strong>
                      </div>
                      {isHostOnLan(activeHost) && formatCleanPeerAddr(activeHost.addr) && (
                        <div className="kr-pro-state-row">
                          <span>{t("proHome.telemLanAddr")}</span>
                          <strong>{formatCleanPeerAddr(activeHost.addr)}</strong>
                        </div>
                      )}
                      {isHostDirectWanP2p(activeHost) && formatCleanPeerAddr(activeHost.addr) && (
                        <div className="kr-pro-state-row">
                          <span>{t("proHome.telemP2pAddr")}</span>
                          <strong>{formatCleanPeerAddr(activeHost.addr)}</strong>
                        </div>
                      )}
                      <div className="kr-pro-state-row">
                        <span>{t("proHome.telemConnTime")}</span>
                        <strong>
                          <SessionElapsedClock activeSessionKey={activeSessionKey} />
                        </strong>
                      </div>
                    </div>

                    <button
                      type="button"
                      className="kr-btn"
                      style={{ width: "100%", height: 30, fontSize: 12, marginTop: 10 }}
                      onClick={() => {
                        const nowElapsedSecs = activeSessionKey
                          ? Math.floor((Date.now() - sessionStartRef.current) / 1000)
                          : 0;
                        const connModeText = formatStageConnectionMode(t, activeHost, udpFastActive);
                        const lanAddrText = isHostOnLan(activeHost)
                          ? formatCleanPeerAddr(activeHost.addr)
                          : "";
                        const p2pAddrText = isHostDirectWanP2p(activeHost)
                          ? formatCleanPeerAddr(activeHost.addr)
                          : "";
                        const report = [
                          `${t("proHome.telemTitle")} — ${activeHost.host_name}`,
                          `${t("proHome.telemLatency")}: ${effRtt}ms (avg ${avgRtt}ms / max ${maxRtt}ms)`,
                          `${t("proHome.telemFps")}: ${liveFpsVal} / ${targetFps} fps`,
                          `${t("proHome.telemBandwidth")}: ${liveSpeedText} (${formatBytesCompact(sessionTrafficBytes)})`,
                          `${t("stage.proResolutionLabel")}: ${streamStats.w || activeTarget.resolution[0]}x${streamStats.h || activeTarget.resolution[1]}`,
                          `${t("proHome.telemCodec")}: ${activeCodecLabel}`,
                          `${t("proHome.telemEncryption")}: ${t("proHome.telemEncryptionVal")}`,
                          `${t("proHome.telemConnType")}: ${connModeText}`,
                          ...(lanAddrText ? [`${t("proHome.telemLanAddr")}: ${lanAddrText}`] : []),
                          ...(p2pAddrText ? [`${t("proHome.telemP2pAddr")}: ${p2pAddrText}`] : []),
                          `${t("proHome.telemConnTime")}: ${formatHms(nowElapsedSecs)}`,
                        ].join("\n");
                        void copyTextSafe(report);
                        setCopiedTelem(true);
                        window.setTimeout(() => setCopiedTelem(false), 1800);
                      }}
                    >
                      {copiedTelem ? t("proHome.telemCopiedToast") : t("proHome.telemCopyAll")}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>

          {/* Native Window Drag Spacer */}
          <div
            className="kr-pro-drag-spacer"
            data-tauri-drag-region={relativeMouseLocked ? undefined : true}
          />

          {/* Right: Contextual Status Pills + Scale + Pan + Mouse Lock + Fullscreen + Control Center */}
          {activeHost && activeTarget && (
            <div className="kr-pro-topbar-right">
              {isDesktopTarget && onToggleRelativeMouse && (
                <button
                  type="button"
                  className={`kr-pro-badge-pill${relativeMouseLocked ? " accent" : ""}`}
                  title={
                    relativeMouseLocked
                      ? t("stage.mouseModeLockedHint")
                      : t("stage.mouseModeControllerHint")
                  }
                  onClick={onToggleRelativeMouse}
                >
                  <span>
                    {relativeMouseLocked
                      ? t("stage.mouseModeLockedShort")
                      : t("stage.mouseModeControllerShort")}
                  </span>
                </button>
              )}

              {isDesktopTarget && onToggleHandTool && (
                <button
                  type="button"
                  className={`kr-pro-icon-btn${handToolActive || spacePanHeld ? " active" : ""}`}
                  title={t("stage.handPanBtnTitle")}
                  aria-label={t("stage.handPanBtnTitle")}
                  onClick={onToggleHandTool}
                >
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.9"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M18 11V6a2 2 0 0 0-2-2 2 2 0 0 0-2 2v1" />
                    <path d="M14 10V4a2 2 0 0 0-2-2 2 2 0 0 0-2 2v6" />
                    <path d="M10 10.5V6a2 2 0 0 0-2-2 2 2 0 0 0-2 2v8" />
                    <path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" />
                  </svg>
                </button>
              )}

              {isDesktopTarget && onChangeStageScaleMode && (
                <div style={{ position: "relative", display: "flex", alignItems: "center" }}>
                  <button
                    type="button"
                    className={`kr-pro-badge-pill${
                      openMenu === "scale" || stageScaleMode !== "adaptive" || fitWindowResolution
                        ? " accent"
                        : ""
                    }`}
                    title={t("stage.scaleMenuTitle")}
                    onClick={() =>
                      setOpenMenu((prev) => (prev === "scale" ? "none" : "scale"))
                    }
                  >
                    <span>
                      {isOneToOneFullscreen
                        ? t("stage.oneToOneFullscreenBtn")
                        : stageScaleMode === "actual_1_1"
                        ? "1:1"
                        : stageScaleMode === "custom"
                        ? `${Math.round(customPhysicalScale * 100)}%`
                        : t("stage.scaleAdaptiveBadge")}
                    </span>
                  </button>

                  {openMenu === "scale" && (
                    <div
                      className="kr-pro-popover"
                      style={{
                        right: 0,
                        top: 34,
                        width: 316,
                        maxWidth: "calc(100vw - 24px)",
                        display: "flex",
                        flexDirection: "column",
                        gap: 8,
                      }}
                    >
                      <div className="kr-pro-cc-head">
                        <span>{t("stage.scaleSectionTitle")}</span>
                        <span style={{ fontSize: 11, color: "var(--text-muted)", fontVariantNumeric: "tabular-nums" }}>
                          {Math.round(effectivePhysicalScale * 100)}%
                        </span>
                      </div>

                      <div className="kr-pro-seg-row">
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "adaptive" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("adaptive")}
                        >
                          {t("stage.scaleAdaptiveBtn")}
                        </button>
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "actual_1_1" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("actual_1_1")}
                        >
                          {t("stage.scaleActual1To1Btn")}
                        </button>
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "custom" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("custom")}
                        >
                          {t("stage.scaleCustomBtn")}
                        </button>
                      </div>

                      {onToggleOneToOneFullscreen && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${isOneToOneFullscreen ? " active" : ""}`}
                          title={
                            isOneToOneFullscreen
                              ? t("stage.exitOneToOneFullscreenTitle")
                              : t("stage.oneToOneFullscreenTitle")
                          }
                          onClick={() => {
                            onToggleOneToOneFullscreen();
                            setOpenMenu("none");
                          }}
                          style={{
                            width: "100%",
                            display: "inline-flex",
                            alignItems: "center",
                            justifyContent: "center",
                            gap: 6,
                            fontWeight: 600,
                          }}
                        >
                          <svg
                            width="13"
                            height="13"
                            viewBox="0 0 24 24"
                            fill="none"
                            stroke="currentColor"
                            strokeWidth="2"
                            strokeLinecap="round"
                            strokeLinejoin="round"
                          >
                            <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3" />
                          </svg>
                          <span>{t("stage.oneToOneFullscreenMenuBtn")}</span>
                        </button>
                      )}

                      <div className="kr-pro-tile-grid-3">
                        {STAGE_CUSTOM_SCALE_PRESETS.map((preset) => {
                          const activePreset =
                            stageScaleMode === "custom" &&
                            Math.abs(customPhysicalScale - preset) < 0.02;
                          return (
                            <button
                              key={preset}
                              type="button"
                              className={`kr-pro-chip-btn${activePreset ? " active" : ""}`}
                              onClick={() => onChangeCustomPhysicalScale?.(preset)}
                            >
                              {Math.round(preset * 100)}%
                            </button>
                          );
                        })}
                      </div>

                      {onChangeCustomPhysicalScale && (
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <span style={{ fontSize: 11, color: "var(--text-secondary)", minWidth: 42 }}>
                            {Math.round(
                              (stageScaleMode === "custom"
                                ? customPhysicalScale
                                : effectivePhysicalScale) * 100
                            )}
                            %
                          </span>
                          <input
                            type="range"
                            min={25}
                            max={300}
                            step={5}
                            value={Math.round(
                              (stageScaleMode === "custom"
                                ? customPhysicalScale
                                : effectivePhysicalScale) * 100
                            )}
                            onChange={(e) =>
                              onChangeCustomPhysicalScale(Number(e.target.value) / 100)
                            }
                            style={{ flex: 1, accentColor: "#6366f1" }}
                          />
                        </div>
                      )}

                      {isDesktopTarget && onChangeFitWindowResolution && (
                        <div className="kr-pro-inline-row">
                          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                            {t("stage.fitWindowResToggleLabel")}
                          </span>
                          <button
                            type="button"
                            disabled={!isTargetRunning || switchingDisplayRes}
                            className={`kr-pro-mini-toggle${fitWindowResolution ? " active" : ""}`}
                            onClick={handleToggleFitWindowResolution}
                          >
                            {fitWindowResolution ? "ON" : "OFF"}
                          </button>
                        </div>
                      )}

                      {canToggleHostHiDpi && (
                        <div className="kr-pro-inline-row">
                          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                            {t("stage.hiDpiToggleLabel")}
                          </span>
                          <button
                            type="button"
                            disabled={!isTargetRunning || switchingDisplayRes}
                            className={`kr-pro-mini-toggle${effectiveHiDpiEnabled ? " active" : ""}`}
                            onClick={handleToggleHostHiDpi}
                          >
                            {effectiveHiDpiEnabled ? "ON" : "OFF"}
                          </button>
                        </div>
                      )}

                      {onToggleMinimap && (
                        <div className="kr-pro-inline-row">
                          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                            {t("stage.minimapToggleLabel")}
                          </span>
                          <button
                            type="button"
                            className={`kr-pro-mini-toggle${minimapEnabled ? " active" : ""}`}
                            onClick={onToggleMinimap}
                          >
                            {minimapEnabled ? "ON" : "OFF"}
                          </button>
                        </div>
                      )}

                      <div style={{ fontSize: 10.5, color: "var(--text-muted)", lineHeight: 1.45 }}>
                        {t("stage.scaleShortcutHints")}
                      </div>
                    </div>
                  )}
                </div>
              )}

              {isDesktopTarget && isStageOverflowing && onToggleMinimap && (
                <button
                  type="button"
                  className={`kr-pro-icon-btn${minimapEnabled ? " active" : ""}`}
                  title={t("stage.minimapToggleLabel")}
                  aria-label={t("stage.minimapToggleLabel")}
                  onClick={onToggleMinimap}
                >
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.9"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <rect x="3" y="4" width="18" height="16" rx="2" />
                    <rect x="11" y="11" width="7" height="6" rx="1" />
                  </svg>
                </button>
              )}

              {viewOnlyMode && (
                <button
                  type="button"
                  className="kr-pro-badge-pill"
                  onClick={onToggleViewOnlyMode}
                >
                  {t("stage.proViewOnly")}
                </button>
              )}

              {!isDesktopTarget && viewport.zoom > 1.01 && onResetViewport && (
                <button
                  type="button"
                  className="kr-pro-badge-pill"
                  title={t("stage.zoomResetTitle")}
                  onClick={onResetViewport}
                >
                  {Math.round(viewport.zoom * 100)}% ↺
                </button>
              )}

              {gamepadConnected && (
                <span className="kr-pro-badge-pill online" title={t("stage.gamepadActiveBadge")}>
                  <svg
                    width="13"
                    height="13"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.9"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <rect x="2" y="6" width="20" height="12" rx="6" />
                    <line x1="6" y1="12" x2="10" y2="12" />
                    <line x1="8" y1="10" x2="8" y2="14" />
                    <circle cx="15.5" cy="10.5" r="1" fill="currentColor" />
                    <circle cx="17.5" cy="13.5" r="1" fill="currentColor" />
                  </svg>
                </span>
              )}

              {onToggleOneToOneFullscreen && (
                <button
                  type="button"
                  className={`kr-pro-badge-pill${isOneToOneFullscreen ? " accent" : ""}`}
                  title={
                    isOneToOneFullscreen
                      ? t("stage.exitOneToOneFullscreenTitle")
                      : t("stage.oneToOneFullscreenTitle")
                  }
                  aria-label={
                    isOneToOneFullscreen
                      ? t("stage.exitOneToOneFullscreenTitle")
                      : t("stage.oneToOneFullscreenTitle")
                  }
                  onClick={onToggleOneToOneFullscreen}
                  style={{ gap: 4, flexShrink: 0 }}
                >
                  <svg
                    width="12"
                    height="12"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2.1"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3" />
                  </svg>
                  <span>{t("stage.oneToOneFullscreenBtn")}</span>
                </button>
              )}

              <button
                type="button"
                className="kr-pro-icon-btn"
                title={isFullscreen ? t("stage.exitFullscreenBtn") : t("stage.fullscreenBtn")}
                aria-label={isFullscreen ? t("stage.exitFullscreenBtn") : t("stage.fullscreenBtn")}
                onClick={onToggleFullscreen}
              >
                {isFullscreen ? (
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M8 3v3a2 2 0 0 1-2 2H3m18 0h-3a2 2 0 0 1-2-2V3m0 18v-3a2 2 0 0 1 2-2h3M3 16h3a2 2 0 0 1 2 2v3" />
                  </svg>
                ) : (
                  <svg
                    width="14"
                    height="14"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="2"
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  >
                    <path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3" />
                  </svg>
                )}
              </button>

              <button
                type="button"
                className={`kr-pro-control-btn${openMenu === "control" ? " active" : ""}`}
                title={t("stage.proControlCenterTooltip")}
                onClick={() =>
                  setOpenMenu((prev) => (prev === "control" ? "none" : "control"))
                }
              >
                <svg
                  width="14"
                  height="14"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.9"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <rect x="3" y="4" width="18" height="6" rx="3" />
                  <circle cx="8" cy="7" r="1.3" fill="currentColor" />
                  <rect x="3" y="14" width="18" height="6" rx="3" />
                  <circle cx="16" cy="17" r="1.3" fill="currentColor" />
                </svg>
                <span>{t("stage.proControlCenterBtn")}</span>
              </button>

              {/* KuKu Pro Desktop Control Center Popover */}
              {openMenu === "control" && (
                <div className="kr-pro-popover kr-pro-control-popover">
                  {/* 1. Stream Quality & FPS */}
                  <section className="kr-pro-cc-section">
                    <div className="kr-pro-cc-head">
                      <span>{t("stage.proSectionStream")}</span>
                      <button
                        type="button"
                        className={`kr-pro-mini-toggle${showHudStats ? " active" : ""}`}
                        onClick={onToggleShowHudStats}
                      >
                        {t("stage.proHudStatsToggle")}
                      </button>
                    </div>

                    <div className="kr-pro-seg-row">
                      {(
                        [
                          {
                            id: "auto" as StreamQualityPreset,
                            label: t("stage.proQualityAutoShort"),
                            active: qualityPreset === "auto",
                          },
                          {
                            id: "p720" as StreamQualityPreset,
                            label: "720P",
                            active:
                              qualityPreset === "p720" ||
                              qualityPreset === "smooth" ||
                              qualityPreset === "low" ||
                              qualityPreset === "ultra_low",
                          },
                          {
                            id: "p1080" as StreamQualityPreset,
                            label: "1080P",
                            active: qualityPreset === "p1080" || qualityPreset === "balanced",
                          },
                          {
                            id: "p2k" as StreamQualityPreset,
                            label: "2K",
                            active: qualityPreset === "p2k",
                          },
                          {
                            id: "p4k" as StreamQualityPreset,
                            label: "4K",
                            active: qualityPreset === "p4k" || qualityPreset === "ultra",
                          },
                          {
                            id: "original" as StreamQualityPreset,
                            label: t("stage.proQualityOriginalShort"),
                            active: qualityPreset === "original",
                          },
                        ]
                      ).map((q) => (
                        <button
                          key={q.id}
                          type="button"
                          disabled={!isTargetRunning}
                          className={`kr-pro-seg-btn${q.active ? " active" : ""}`}
                          onClick={() => applyPreset(q.id)}
                        >
                          {q.label}
                        </button>
                      ))}
                    </div>

                    <div className="kr-pro-seg-row">
                      <button
                        type="button"
                        disabled={!isTargetRunning}
                        className={`kr-pro-seg-btn${fpsAuto ? " active" : ""}`}
                        onClick={() => onChangeTargetFps?.(null)}
                      >
                        {t("stage.fpsDynamicShort")}
                      </button>
                      {([30, 60, 90, 120, 144] as const).map((fpsVal) => {
                        const fpsList = [30, 60, 90, 120, 144] as const;
                        const activeFpsChip = fpsList.reduce((best, cur) =>
                          Math.abs(cur - targetFps) < Math.abs(best - targetFps) ? cur : best
                        );
                        const isChipActive = !fpsAuto && activeFpsChip === fpsVal;
                        return (
                          <button
                            key={fpsVal}
                            type="button"
                            disabled={!isTargetRunning}
                            className={`kr-pro-seg-btn${isChipActive ? " active" : ""}`}
                            onClick={() => onChangeTargetFps?.(fpsVal)}
                          >
                            {fpsVal}
                          </button>
                        );
                      })}
                    </div>

                    {isDesktopTarget && activeTarget && (
                      <>
                        <div className="kr-pro-inline-row">
                          <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                            {t("stage.proHostDisplayResLabel")}
                          </span>
                          <select
                            aria-label="host-display-resolution"
                            className="kr-input"
                            disabled={!isTargetRunning || switchingDisplayRes}
                            value={(() => {
                              if (fitWindowResolution) return "fit_window";
                              const cur = displayModesInfo?.current ?? activeTarget.resolution;
                              const orig = displayModesInfo?.original ?? activeTarget.resolution;
                              if (cur[0] === orig[0] && cur[1] === orig[1]) {
                                return "restore";
                              }
                              return `${cur[0]}x${cur[1]}`;
                            })()}
                            onChange={(e) => handleSelectHostDisplayRes(e.target.value)}
                            style={{
                              height: 26,
                              minHeight: 26,
                              padding: "0 8px",
                              fontSize: 11.5,
                              width: 166,
                            }}
                          >
                            {(() => {
                              const cur = displayModesInfo?.current ?? activeTarget.resolution;
                              const orig = displayModesInfo?.original ?? activeTarget.resolution;
                              const modes = displayModesInfo?.modes ?? [
                                { width: orig[0], height: orig[1], is_native: true },
                              ];
                              const hasCurrentInList =
                                (cur[0] === orig[0] && cur[1] === orig[1]) ||
                                modes.some((m) => m.width === cur[0] && m.height === cur[1]);
                              return (
                                <>
                                  <option value="fit_window">
                                    {fitWindowResolution
                                      ? t("stage.proHostDisplayResFitWindowActive", {
                                          w: cur[0],
                                          h: cur[1],
                                        })
                                      : t("stage.proHostDisplayResFitWindow")}
                                  </option>
                                  <option value="restore">
                                    {t("stage.proHostDisplayResRestore", {
                                      w: orig[0],
                                      h: orig[1],
                                    })}
                                  </option>
                                  {!fitWindowResolution && !hasCurrentInList && (
                                    <option value={`${cur[0]}x${cur[1]}`}>
                                      {cur[0]}×{cur[1]}
                                      {effectiveHiDpiEnabled ? " (HiDPI)" : ""}
                                    </option>
                                  )}
                                  {modes
                                    .filter((m) => !(m.width === orig[0] && m.height === orig[1]))
                                    .map((m) => (
                                      <option
                                        key={`${m.width}x${m.height}`}
                                        value={`${m.width}x${m.height}`}
                                      >
                                        {m.width}×{m.height}
                                        {m.has_hi_dpi && (effectiveHiDpiEnabled || !m.has_lo_dpi)
                                          ? " (HiDPI)"
                                          : ""}
                                      </option>
                                    ))}
                                </>
                              );
                            })()}
                          </select>
                        </div>

                        {savedDisplayResPolicy && (
                          <div
                            className="kr-pro-inline-row"
                            style={{
                              padding: "3px 8px",
                              borderRadius: 8,
                              background: "rgba(59, 130, 246, 0.1)",
                              border: "1px solid rgba(59, 130, 246, 0.25)",
                            }}
                          >
                            <span
                              style={{
                                fontSize: 11,
                                color: "var(--accent, #60a5fa)",
                                fontWeight: 550,
                              }}
                            >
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
                                className="kr-pro-mini-toggle"
                                onClick={onClearDisplayResolutionPolicy}
                                style={{ height: 20, padding: "0 7px", fontSize: 10.5 }}
                              >
                                {t("stage.resScopeClearRuleBtn")}
                              </button>
                            )}
                          </div>
                        )}

                        {onChangeFitWindowResolution && (
                          <div className="kr-pro-inline-row">
                            <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                              {t("stage.fitWindowResToggleLabel")}
                            </span>
                            <button
                              type="button"
                              aria-label="toggle-fit-window-resolution"
                              disabled={!isTargetRunning || switchingDisplayRes}
                              className={`kr-pro-mini-toggle${fitWindowResolution ? " active" : ""}`}
                              onClick={handleToggleFitWindowResolution}
                            >
                              {fitWindowResolution ? "ON" : "OFF"}
                            </button>
                          </div>
                        )}

                        {canToggleHostHiDpi && (
                          <div className="kr-pro-inline-row">
                            <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                              {t("stage.hiDpiToggleLabel")}
                            </span>
                            <button
                              type="button"
                              aria-label="toggle-host-hidpi"
                              disabled={!isTargetRunning || switchingDisplayRes}
                              className={`kr-pro-mini-toggle${effectiveHiDpiEnabled ? " active" : ""}`}
                              onClick={handleToggleHostHiDpi}
                            >
                              {effectiveHiDpiEnabled ? "ON" : "OFF"}
                            </button>
                          </div>
                        )}
                      </>
                    )}

                    {onApplyStreamQuality && (
                      <div className="kr-pro-inline-row">
                        <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                          {t("stage.proBitrateCapLabel")}
                        </span>
                        <select
                          aria-label="custom-bitrate"
                          className="kr-input"
                          disabled={!isTargetRunning}
                          value={customBitrateMbps != null ? String(customBitrateMbps) : ""}
                          onChange={(e) => {
                            const raw = e.target.value;
                            onApplyStreamQuality(
                              qualityPreset,
                              raw === "" ? null : Number(raw)
                            );
                          }}
                          style={{
                            height: 26,
                            minHeight: 26,
                            padding: "0 8px",
                            fontSize: 11.5,
                            width: 124,
                          }}
                        >
                          <option value="">{t("stage.bitrateAuto")}</option>
                          <option value="2">2 Mbps</option>
                          <option value="4">4 Mbps</option>
                          <option value="8">8 Mbps</option>
                          <option value="12">12 Mbps</option>
                          <option value="16">16 Mbps</option>
                          <option value="20">20 Mbps</option>
                          <option value="30">30 Mbps</option>
                          <option value="50">50 Mbps</option>
                        </select>
                      </div>
                    )}
                  </section>

                  <div className="kr-pro-divider" />

                  {/* 2. Pointer & Input Mode */}
                  <section className="kr-pro-cc-section">
                    <div className="kr-pro-cc-head">
                      <span>{t("stage.proSectionInput")}</span>
                      <button
                        type="button"
                        className={`kr-pro-mini-toggle${floatingBallEnabled ? " active" : ""}`}
                        onClick={() => setFloatingBallEnabled((v) => !v)}
                      >
                        {t("proHome.floatingBallToggle")}
                      </button>
                    </div>
                    {isDesktopTarget && onToggleRelativeMouse && (
                      <div className="kr-pro-seg-row">
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${!relativeMouseLocked ? " active" : ""}`}
                          onClick={() => {
                            if (relativeMouseLocked) {
                              onToggleRelativeMouse();
                            }
                          }}
                        >
                          {t("stage.mouseModeControllerShort")}
                        </button>
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${relativeMouseLocked ? " active" : ""}`}
                          onClick={() => {
                            if (!relativeMouseLocked) {
                              onToggleRelativeMouse();
                              setOpenMenu("none");
                            }
                          }}
                        >
                          {t("stage.mouseModeLockedShort")}
                        </button>
                      </div>
                    )}
                    {isDesktopTarget && onChangeStageScaleMode && (
                      <div className="kr-pro-seg-row">
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "adaptive" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("adaptive")}
                        >
                          {t("stage.scaleAdaptiveBtn")}
                        </button>
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "actual_1_1" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("actual_1_1")}
                        >
                          {t("stage.scaleActual1To1Btn")}
                        </button>
                        <button
                          type="button"
                          className={`kr-pro-seg-btn${stageScaleMode === "custom" ? " active" : ""}`}
                          onClick={() => onChangeStageScaleMode("custom")}
                        >
                          {t("stage.scaleCustomBtn")}
                        </button>
                      </div>
                    )}
                    {isDesktopTarget && onChangePointerSpeed && (
                      <div className="kr-pro-inline-row">
                        <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                          {t("stage.pointerSpeedLabel", { speed: pointerSpeed.toFixed(1) })}
                        </span>
                        <input
                          type="range"
                          min={0.4}
                          max={3.0}
                          step={0.1}
                          value={pointerSpeed}
                          onChange={(e) => onChangePointerSpeed(Number(e.target.value))}
                          style={{ width: 128, accentColor: "#6366f1" }}
                        />
                      </div>
                    )}
                    <div className="kr-pro-tile-grid-2">
                      {onToggleOneToOneFullscreen && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${isOneToOneFullscreen ? " active" : ""}`}
                          title={
                            isOneToOneFullscreen
                              ? t("stage.exitOneToOneFullscreenTitle")
                              : t("stage.oneToOneFullscreenTitle")
                          }
                          onClick={() => {
                            onToggleOneToOneFullscreen();
                            setOpenMenu("none");
                          }}
                        >
                          {t("stage.oneToOneFullscreenMenuBtn")}
                        </button>
                      )}

                      {isDesktopTarget && onToggleHandTool && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${handToolActive || spacePanHeld ? " active" : ""}`}
                          onClick={onToggleHandTool}
                        >
                          {t("stage.handPanTileBtn")}
                        </button>
                      )}

                      {isDesktopTarget && onToggleMinimap && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${minimapEnabled ? " active" : ""}`}
                          onClick={onToggleMinimap}
                        >
                          {t("stage.minimapToggleLabel")}
                        </button>
                      )}

                      {onToggleViewOnlyMode && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${viewOnlyMode ? " active" : ""}`}
                          onClick={onToggleViewOnlyMode}
                        >
                          {t("stage.proViewOnly")}
                        </button>
                      )}

                      {isDesktopTarget && onToggleSmartMacWinMap ? (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${smartMacWinMap ? " active" : ""}`}
                          onClick={onToggleSmartMacWinMap}
                        >
                          {t("stage.proSmartKeymap")}
                        </button>
                      ) : (
                        onToggleKeymapMaster && (
                          <button
                            type="button"
                            className={`kr-pro-tile-btn${activeKeymap ? " active" : ""}`}
                            onClick={onToggleKeymapMaster}
                          >
                            {activeKeymap
                              ? t("drawer.activeKeymapBtn")
                              : t("drawer.activateKeymapBtn")}
                          </button>
                        )
                      )}

                      {isDesktopTarget && onToggleCaptureSystemShortcuts && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${captureSystemShortcuts ? " active" : ""}`}
                          title={t("stage.proSystemKeyGrabDesc")}
                          onClick={onToggleCaptureSystemShortcuts}
                        >
                          {t("stage.proSystemKeyGrab")}
                        </button>
                      )}

                      {onToggleTrackpadGesturePassthrough && (
                        <button
                          type="button"
                          className={`kr-pro-tile-btn${trackpadGesturePassthrough ? " active" : ""}`}
                          title={t("stage.proTrackpadPassthroughDesc")}
                          onClick={onToggleTrackpadGesturePassthrough}
                        >
                          {t("stage.proTrackpadPassthrough")}
                        </button>
                      )}

                      {isDesktopTarget &&
                        activeTarget?.capabilities.desktop?.supports_hide_host_cursor !== false &&
                        onToggleHostCursorHidden && (
                          <button
                            type="button"
                            className={`kr-pro-tile-btn${hostCursorHidden ? " active" : ""}`}
                            title={t("stage.hideHostCursorDesc")}
                            onClick={onToggleHostCursorHidden}
                          >
                            {t("stage.hideHostCursorBtn")}
                          </button>
                        )}

                      <button
                        type="button"
                        className={`kr-pro-tile-btn${cssRotated90 ? " active" : ""}`}
                        onClick={() => {
                          if (isDesktopTarget && onToggleRotateScreen) {
                            onToggleRotateScreen();
                          } else {
                            onSendNav("rotate");
                          }
                        }}
                      >
                        {t("stage.proRotate90")}
                      </button>
                    </div>
                  </section>

                  <div className="kr-pro-divider" />

                  {/* 3. Quick System Shortcuts */}
                  <section className="kr-pro-cc-section">
                    <div className="kr-pro-cc-head">
                      <span>{t("stage.proSectionShortcuts")}</span>
                      {isDesktopTarget && (onToggleStickyModifier || onTapVirtualHidKey) && (
                        <button
                          type="button"
                          className={`kr-pro-mini-toggle${virtualKeysOpen ? " active" : ""}`}
                          onClick={() => setVirtualKeysOpen((v) => !v)}
                        >
                          {t("stage.proVirtualKeysToggle")}
                        </button>
                      )}
                    </div>

                    {isDesktopTarget ? (
                      <>
                        <div className="kr-pro-tile-grid-3">
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd_space" : "task_manager");
                              setOpenMenu("none");
                            }}
                          >
                            {isMacTarget
                              ? t("stage.desktopSpotlight")
                              : t("stage.desktopTaskMgr")}
                          </button>
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd+tab" : "alt_tab");
                              setOpenMenu("none");
                            }}
                          >
                            {t("stage.desktopSwitchApp")}
                          </button>
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.("win_d");
                              setOpenMenu("none");
                            }}
                          >
                            {t("stage.desktopShowDesktop")}
                          </button>
                          {isMacTarget && (
                            <>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("space_left");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macSpaceLeft")}
                              </button>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("mission_control");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macMissionControl")}
                              </button>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("space_right");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macSpaceRight")}
                              </button>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("app_expose");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macAppExpose")}
                              </button>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("launchpad");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macLaunchpad")}
                              </button>
                              <button
                                type="button"
                                className="kr-pro-chip-btn"
                                onClick={() => {
                                  onSendKeyCombo?.("input_source_switch");
                                  setOpenMenu("none");
                                }}
                              >
                                {t("stage.macInputSource")}
                              </button>
                            </>
                          )}
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.("lock_screen");
                              setOpenMenu("none");
                            }}
                          >
                            {t("stage.desktopLockScreen")}
                          </button>
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.("ctrl_alt_del");
                              setOpenMenu("none");
                            }}
                          >
                            {t("stage.proCtrlAltDel")}
                          </button>
                          <button
                            type="button"
                            className="kr-pro-chip-btn"
                            onClick={() => {
                              onSendKeyCombo?.("wake_screen");
                              setOpenMenu("none");
                            }}
                          >
                            {t("stage.proWakeScreen")}
                          </button>
                        </div>

                        {virtualKeysOpen && (
                          <div className="kr-pro-vkeys-wrap">
                            {onToggleStickyModifier &&
                              [
                                { bit: 0x01, label: "Ctrl" },
                                { bit: 0x02, label: "Shift" },
                                { bit: 0x04, label: "Alt" },
                                { bit: 0x08, label: isMacTarget ? "Cmd" : "Win" },
                              ].map((m) => (
                                <button
                                  key={m.bit}
                                  type="button"
                                  className={`kr-pro-vkey-btn${
                                    (stickyModifiers & m.bit) !== 0 ? " active" : ""
                                  }`}
                                  onClick={() => onToggleStickyModifier(m.bit)}
                                >
                                  {m.label}
                                </button>
                              ))}
                            {onTapVirtualHidKey &&
                              [
                                ...(isMacTarget ? [{ u: 0xee, l: "Fn" }] : []),
                                { u: 0x29, l: "Esc" },
                                { u: 0x2b, l: "Tab" },
                                { u: 0x4c, l: "Del" },
                                { u: 0x50, l: "←" },
                                { u: 0x52, l: "↑" },
                                { u: 0x51, l: "↓" },
                                { u: 0x4f, l: "→" },
                              ].map((k) => (
                                <button
                                  key={k.u}
                                  type="button"
                                  className="kr-pro-vkey-btn"
                                  onClick={() => onTapVirtualHidKey(k.u)}
                                >
                                  {k.l}
                                </button>
                              ))}
                          </div>
                        )}
                      </>
                    ) : (
                      <div className="kr-pro-tile-grid-3">
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("back")}
                        >
                          {t("stage.navBack")}
                        </button>
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("home")}
                        >
                          {t("stage.navHome")}
                        </button>
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("recents")}
                        >
                          {t("stage.navRecents")}
                        </button>
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("vol_up")}
                        >
                          {t("stage.navVolUp")}
                        </button>
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("vol_down")}
                        >
                          {t("stage.navVolDown")}
                        </button>
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => onSendNav("wake")}
                        >
                          {t("stage.proWakeScreen")}
                        </button>
                        {onStopTarget &&
                          isTargetRunning &&
                          activeTarget.capabilities.android?.supports_vm_lifecycle && (
                            <button
                              type="button"
                              className="kr-pro-chip-btn"
                              onClick={() => {
                                onStopTarget(activeHost.host_id, activeTarget.id);
                                setOpenMenu("none");
                              }}
                            >
                              {t("hosts.stopTarget")}
                            </button>
                          )}
                      </div>
                    )}
                  </section>

                  <div className="kr-pro-divider" />

                  {/* 4. Collaboration & Privacy Tools */}
                  <section className="kr-pro-cc-section">
                    <div className="kr-pro-cc-head">
                      <span>{t("stage.proSectionTools")}</span>
                      {onToggleAutoClipboard && (
                        <button
                          type="button"
                          className={`kr-pro-mini-toggle${autoClipboard ? " active" : ""}`}
                          onClick={onToggleAutoClipboard}
                        >
                          {t("stage.autoClipBtn")}
                        </button>
                      )}
                    </div>

                    <div className="kr-pro-tile-grid-3">
                      {onOpenFileTransfer && (
                        <button
                          type="button"
                          className="kr-pro-chip-btn"
                          onClick={() => {
                            setOpenMenu("none");
                            onOpenFileTransfer();
                          }}
                        >
                          {t("stage.proFileTransferBtn")}
                        </button>
                      )}
                      <button
                        type="button"
                        className="kr-pro-chip-btn"
                        onClick={onPushClipboard}
                      >
                        {t("stage.pushClipBtn")}
                      </button>
                      <button
                        type="button"
                        className="kr-pro-chip-btn"
                        onClick={onPullClipboard}
                      >
                        {t("stage.pullClipBtn")}
                      </button>
                    </div>

                    <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
                      <input
                        className="kr-input"
                        style={{ flex: 1, minWidth: 0, height: 29, fontSize: 12 }}
                        value={quickTextInput}
                        onChange={(e) => setQuickTextInput(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter" && quickTextInput) {
                            onSendText();
                          }
                        }}
                        placeholder={t("stage.textInputPlaceholder")}
                      />
                      <button
                        type="button"
                        className="kr-btn primary"
                        style={{ height: 29, minHeight: 29, padding: "0 10px", fontSize: 12 }}
                        disabled={!quickTextInput}
                        onClick={onSendText}
                      >
                        {t("stage.sendTextBtn")}
                      </button>
                    </div>

                    {isDesktopTarget && (
                      <div className="kr-pro-tile-grid-3">
                        {onToggleRemoteAudio && (
                          <button
                            type="button"
                            className={`kr-pro-chip-btn${remoteAudioEnabled ? " active" : ""}`}
                            onClick={onToggleRemoteAudio}
                          >
                            {remoteAudioEnabled ? t("kuku.remoteAudioOn") : t("kuku.remoteAudioOff")}
                          </button>
                        )}
                        {onToggleHostMuted && (
                          <button
                            type="button"
                            className={`kr-pro-chip-btn${hostMuted ? " active" : ""}`}
                            onClick={onToggleHostMuted}
                          >
                            {t("stage.proHostMute")}
                          </button>
                        )}
                        {onToggleBlackout && (
                          <button
                            type="button"
                            className={`kr-pro-chip-btn${blackoutEnabled ? " active" : ""}`}
                            onClick={onToggleBlackout}
                          >
                            {t("stage.proPrivacyBlackout")}
                          </button>
                        )}
                        {onToggleLockHostOnExit && (
                          <button
                            type="button"
                            className={`kr-pro-chip-btn${lockHostOnExit ? " active" : ""}`}
                            onClick={onToggleLockHostOnExit}
                          >
                            {t("stage.proLockOnExit")}
                          </button>
                        )}
                      </div>
                    )}

                    {activeHost.supports_remote_ota && (() => {
                      const hostSt = remoteHostUpdateStatus;
                      const hostCurVer = hostSt?.current_version || activeHost.host_app_version || "";
                      const otaActive = isRemoteHostOtaActive(hostSt) || triggeringHostOta;
                      const otaDone = isRemoteHostOtaDone(hostSt);
                      const otaError = isRemoteHostOtaError(hostSt);
                      const hasUpdate = hasRemoteHostOtaUpdate(hostSt);
                      const pct = hostSt
                        ? Math.min(100, Math.max(0, Math.round(hostSt.percent || 0)))
                        : 0;
                      const tierBg =
                        hostSt?.update_mode === "ui_hot"
                          ? "rgba(34, 197, 94, 0.16)"
                          : hostSt?.update_mode === "core_silent"
                          ? "rgba(99, 102, 241, 0.2)"
                          : "rgba(245, 158, 11, 0.16)";
                      const tierColor =
                        hostSt?.update_mode === "ui_hot"
                          ? "#4ade80"
                          : hostSt?.update_mode === "core_silent"
                          ? "#a5b4fc"
                          : "#fbbf24";

                      return (
                        <div
                          style={{
                            padding: "8px 10px",
                            borderRadius: 9,
                            background: "rgba(255, 255, 255, 0.04)",
                            border: "1px solid var(--border-subtle)",
                            display: "flex",
                            flexDirection: "column",
                            gap: 6,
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
                            <span style={{ fontSize: 11.5, fontWeight: 700, color: "var(--text-strong)" }}>
                              {t("stage.hostOtaMenuBtn")}
                            </span>
                            <span
                              style={{
                                fontSize: 10.5,
                                color: "var(--text-muted)",
                                fontVariantNumeric: "tabular-nums",
                              }}
                            >
                              {hostCurVer ? `v${hostCurVer.replace(/^v/i, "")}` : "—"}
                              {hasUpdate && hostSt?.latest_version
                                ? ` → v${hostSt.latest_version.replace(/^v/i, "")}`
                                : ""}
                            </span>
                          </div>

                          {hostSt && hostSt.update_mode !== "none" && (
                            <div
                              style={{
                                display: "flex",
                                alignItems: "center",
                                justifyContent: "space-between",
                                gap: 6,
                                flexWrap: "wrap",
                              }}
                            >
                              <span
                                style={{
                                  fontSize: 10.5,
                                  fontWeight: 600,
                                  padding: "2px 7px",
                                  borderRadius: 999,
                                  background: tierBg,
                                  color: tierColor,
                                }}
                              >
                                {getRemoteHostOtaTierLabel(hostSt.update_mode, t)}
                              </span>
                              {hostSt.file_size_bytes > 0 && (
                                <span style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                                  {formatRemoteHostOtaBytes(hostSt.file_size_bytes)}
                                </span>
                              )}
                            </div>
                          )}

                          {hostSt && (otaActive || otaDone || otaError) && (
                            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                              <div
                                style={{
                                  display: "flex",
                                  justifyContent: "space-between",
                                  gap: 6,
                                  fontSize: 10.5,
                                  color: otaError
                                    ? "#f87171"
                                    : otaDone
                                    ? "#4ade80"
                                    : "var(--text-secondary)",
                                }}
                              >
                                <span style={{ minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                  {getRemoteHostOtaStageLabel(hostSt, t)}
                                </span>
                                <span style={{ fontVariantNumeric: "tabular-nums", flexShrink: 0 }}>
                                  {pct}%
                                </span>
                              </div>
                              <div
                                style={{
                                  width: "100%",
                                  height: 4,
                                  borderRadius: 999,
                                  background: "rgba(148, 163, 184, 0.2)",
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
                                      : "var(--accent-btn-grad)",
                                    transition: "width 0.16s ease",
                                  }}
                                />
                              </div>
                            </div>
                          )}

                          {hostSt?.changelog && hasUpdate && (
                            <div
                              style={{
                                fontSize: 10.5,
                                color: "var(--text-muted)",
                                lineHeight: 1.4,
                                maxHeight: 44,
                                overflowY: "auto",
                              }}
                            >
                              {hostSt.changelog}
                            </div>
                          )}

                          <div style={{ display: "flex", gap: 6 }}>
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ flex: 1, height: 26, minHeight: 26, fontSize: 11, padding: "0 8px" }}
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
                                style={{ flex: 1, height: 26, minHeight: 26, fontSize: 11, padding: "0 8px" }}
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
                        </div>
                      );
                    })()}

                    {onDisconnectSession && (
                      <button
                        type="button"
                        className="kr-pro-disconnect-btn"
                        onClick={() => {
                          setOpenMenu("none");
                          onDisconnectSession();
                        }}
                      >
                        {t("stage.proDisconnectBtn")}
                      </button>
                    )}
                  </section>
                </div>
              )}
            </div>
          )}
        </header>
      </div>

      {/* KuKu Pro ViewMode Floating Top Bar (`ViewModeToolbarView`, §5.4) */}
      {viewOnlyMode && !viewBarHidden && activeHost && activeTarget && (
        <div
          className="kr-pro-viewmode-bar"
          onClickCapture={blurToolbarButtonOnMouseClick}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
            <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <path d="M1 12s4-7 11-7 11 7 11 7-4 7-11 7-11-7-11-7z" />
              <circle cx="12" cy="12" r="3" />
            </svg>
            {t("proHome.viewModeBarLabel")}
          </span>
          <span className="kr-pro-vm-sep" />
          <button
            type="button"
            className="kr-pro-vm-btn primary"
            onClick={() => onToggleViewOnlyMode?.()}
          >
            {t("proHome.viewModeResumeCtrl")}
          </button>
          {viewport.zoom > 1.01 && onResetViewport && (
            <button type="button" className="kr-pro-vm-btn" onClick={onResetViewport}>
              {t("proHome.viewModeReset")}
            </button>
          )}
          <button
            type="button"
            className="kr-pro-vm-btn"
            onClick={() => setViewBarHidden(true)}
          >
            × {t("proHome.viewModeHide")}
          </button>
        </div>
      )}

      {/* KuKu Pro Draggable Edge-Snapping FloatingBall + Horizontal Bar (`FloatingBallView`, §5.2) */}
      {floatingBallEnabled && activeHost && activeTarget && (
        <div
          className="kr-pro-fb-anchor"
          style={{
            right: fbPos.right,
            top: fbPos.top,
            pointerEvents: relativeMouseLocked ? "none" : undefined,
            cursor: relativeMouseLocked ? "none" : undefined,
          }}
          onClickCapture={blurToolbarButtonOnMouseClick}
        >
          {floatingBallExpanded && (
            <div className="kr-pro-fb-bar">
              <button
                type="button"
                className="kr-pro-fb-item"
                onClick={onToggleFullscreen}
              >
                <span>{t("proHome.fbScreens")}</span>
              </button>
              {isDesktopTarget && onToggleHostMuted && (
                <button
                  type="button"
                  className={`kr-pro-fb-item${hostMuted ? " active" : ""}`}
                  onClick={onToggleHostMuted}
                >
                  <span>{t("proHome.fbMute")}</span>
                </button>
              )}
              <button
                type="button"
                className="kr-pro-fb-item"
                onClick={() =>
                  applyPreset(
                    qualityPreset === "original" ||
                      qualityPreset === "p4k" ||
                      qualityPreset === "ultra"
                      ? "auto"
                      : "p4k"
                  )
                }
              >
                <span>{t("proHome.fbQuality")}</span>
              </button>
              {isDesktopTarget && onToggleRelativeMouse && (
                <button
                  type="button"
                  className={`kr-pro-fb-item${relativeMouseLocked ? " active" : ""}`}
                  onClick={onToggleRelativeMouse}
                >
                  <span>{t("proHome.fbMouse")}</span>
                </button>
              )}
              <button
                type="button"
                className={`kr-pro-fb-item${viewOnlyMode ? " active" : ""}`}
                onClick={() => onToggleViewOnlyMode?.()}
              >
                <span>{t("proHome.fbViewOnly")}</span>
              </button>
              {onOpenFileTransfer && (
                <button
                  type="button"
                  className="kr-pro-fb-item"
                  onClick={onOpenFileTransfer}
                >
                  <span>{t("proHome.fbFiles")}</span>
                </button>
              )}
              <button
                type="button"
                className="kr-pro-fb-item"
                onClick={() => {
                  setFloatingBallExpanded(false);
                  if (isFullscreen) setHoverTopFullscreen(true);
                  setOpenMenu("control");
                }}
              >
                <span>⋯ {t("proHome.fbMore")}</span>
              </button>
            </div>
          )}

          <button
            type="button"
            className={`kr-pro-floating-ball${floatingBallExpanded ? " open" : ""}`}
            onPointerDown={(e) => {
              e.stopPropagation();
              capturePointerSafe(e.currentTarget, e.pointerId);
              fbDragRef.current = {
                active: true,
                moved: false,
                startX: e.clientX,
                startY: e.clientY,
                startRight: fbPos.right,
                startTop: fbPos.top,
              };
            }}
            onPointerMove={(e) => {
              const g = fbDragRef.current;
              if (!g.active) return;
              const dx = e.clientX - g.startX;
              const dy = e.clientY - g.startY;
              if (Math.hypot(dx, dy) > 5) g.moved = true;
              if (!g.moved) return;
              const maxR = Math.max(12, window.innerWidth - 60);
              const maxT = Math.max(48, window.innerHeight - 60);
              setFbPos({
                right: Math.min(maxR, Math.max(10, g.startRight - dx)),
                top: Math.min(maxT, Math.max(46, g.startTop + dy)),
              });
            }}
            onPointerUp={() => {
              const g = fbDragRef.current;
              g.active = false;
              if (!g.moved) {
                setFloatingBallExpanded((v) => !v);
              } else {
                // Edge-snap horizontally to nearest side (KuKu Pro FloatingBall behavior)
                setFbPos((prev) => ({
                  right:
                    prev.right > window.innerWidth / 2
                      ? Math.max(12, window.innerWidth - 58)
                      : 14,
                  top: prev.top,
                }));
              }
            }}
          >
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: 999,
                background: signalColor,
                boxShadow: `0 0 8px ${signalColor}`,
              }}
            />
          </button>
        </div>
      )}
    </>
  );
}
