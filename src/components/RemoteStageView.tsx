import {
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import type {
  AccountSessionView,
  BuiltinKeymapSummary,
  ConnectedHostView,
  KeymapProfile,
  PipelineDiagnostics,
  RemoteTargetSummary,
  StreamQualityPreset,
} from "../types/remote";
import type { DesktopTouchMode, ViewportTransform } from "../utils/kukuDesktopInput";
import { KukuLogo, OfflineScreenArt } from "./Icons";
import { MobileKeyboardDock } from "./MobileKeyboardDock";
import { MobileControlCenter } from "./MobileControlCenter";
import { LandscapeEdgeTriggers, MobileGestureGuide } from "./MobileGestureGuide";

interface RemoteStageViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  account: AccountSessionView | null;
  wallEntries: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }>;
  singleWindowMode?: boolean;
  activeHost: ConnectedHostView | null;
  activeTarget: RemoteTargetSummary | null;
  streamStats: { fps: number; w: number; h: number };
  hasFirstFrame: boolean;
  streamStale: boolean;
  setStreamStale: (v: boolean) => void;
  activeKeymap: KeymapProfile | null;
  presets?: BuiltinKeymapSummary[];
  onToggleKeymapMaster?: () => void;
  onSelectPreset?: (preset: BuiltinKeymapSummary) => void;
  keyboardInsetPx: number;
  softKeyboardVisible?: boolean;
  quickTextInput: string;
  setQuickTextInput: (v: string) => void;
  canvasRef: RefObject<HTMLCanvasElement | null>;
  stageBoxRef?: RefObject<HTMLDivElement | null>;
  stageWrapRef?: RefObject<HTMLDivElement | null>;
  onCanvasPointer: (
    phase: "down" | "move" | "up",
    e: ReactPointerEvent<HTMLElement>
  ) => void;
  onCanvasWheel?: (e: React.WheelEvent<HTMLElement>) => void;
  onDesktopRightClick?: () => void;
  onFloatingMouseButton?: (buttonMask: number, pressed: boolean) => void;
  onFloatingWheelDelta?: (dy: number) => void;
  qualityPreset?: StreamQualityPreset;
  onChangeQualityPreset?: (preset: StreamQualityPreset) => void;
  targetFps?: number;
  onChangeTargetFps?: (fps: number) => void;
  customBitrateMbps?: number | null;
  onApplyStreamQuality?: (preset: StreamQualityPreset, customMbps: number | null) => void;
  sessionTrafficBytes?: number;
  liveRttMs?: number;
  udpFastActive?: boolean;
  activeCodecLabel?: string;
  liveSpeedKbps?: number;
  autoEquilibriumTier?: number;
  pipelineDiag?: PipelineDiagnostics;
  relativeMouseLocked?: boolean;
  onToggleRelativeMouse?: () => void;
  remoteCursorCss?: string;
  autoClipboard?: boolean;
  onToggleAutoClipboard?: () => void;
  onSendKeyCombo?: (combo: string) => void;
  gamepadConnected?: boolean;
  desktopTouchMode?: DesktopTouchMode;
  onChangeDesktopTouchMode?: (mode: DesktopTouchMode) => void;
  viewport?: ViewportTransform;
  onResetViewport?: () => void;
  virtualCursor?: { x: number; y: number; visible: boolean; dragging: boolean };
  virtualCursorDomRef?: RefObject<HTMLDivElement | null>;
  pointerSpeed?: number;
  onChangePointerSpeed?: (speed: number) => void;
  autoHideCursor?: boolean;
  onToggleAutoHideCursor?: () => void;
  viewOnlyMode?: boolean;
  onToggleViewOnlyMode?: () => void;
  cssRotated90?: boolean;
  onToggleRotateScreen?: () => void;
  rightClickModeHeld?: boolean;
  onRightClickModeHold?: (held: boolean) => void;
  onModifierHold?: (bit: number, held: boolean) => void;
  hostMuted?: boolean;
  onToggleHostMuted?: () => void;
  restoreSoundOnExit?: boolean;
  onToggleRestoreSoundOnExit?: () => void;
  blackoutEnabled?: boolean;
  onToggleBlackout?: () => void;
  lockHostOnExit?: boolean;
  onToggleLockHostOnExit?: () => void;
  autoUnlockEnabled?: boolean;
  autoUnlockPassword?: string;
  onChangeAutoUnlock?: (enabled: boolean, password: string) => void;
  onTriggerAutoUnlockNow?: () => void;
  forceSafeRelay?: boolean;
  onToggleForceSafeRelay?: () => void;
  onEnterMiniWindow?: () => void;
  onOpenFileTransfer?: () => void;
  onDisconnectSession?: () => void;
  smartMacWinMap?: boolean;
  onToggleSmartMacWinMap?: () => void;
  stickyModifiers?: number;
  onToggleStickyModifier?: (bit: number) => void;
  onSetStickyModifiers?: (mask: number) => void;
  onTapVirtualHidKey?: (usage: number, modifiersOverride?: number) => void;
  onDirectText?: (text: string) => void;
  onSelectTarget: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onRemoveFromWall: (hostId: string, targetId: string) => void;
  onStartTarget: (hostId: string, targetId: string) => void;
  onStopTarget?: (hostId: string, targetId: string) => void;
  onReconnect: () => void;
  reconnectStatus?: {
    active: boolean;
    attempt: number;
    maxAttempts: number;
    exhausted: boolean;
  } | null;
  onRetryReconnectNow?: () => void;
  onSendNav: (
    nav: "back" | "home" | "recents" | "vol_up" | "vol_down" | "rotate" | "wake" | "lock"
  ) => void;
  onSendText: () => void;
  onPushClipboard: () => void;
  onPullClipboard: () => void;
  onBackToDevices: () => void;
  onOpenAuthModal: () => void;
  stageBackHandlerRef?: React.MutableRefObject<(() => boolean) | null>;
}

const GUIDE_SEEN_KEY = "kuku-remote-guide-v2-seen";
const MOUSE_BTN_POS_KEY = "kuku.remote.mouseBtnPos.v1";
const SHOW_HUD_STATS_KEY = "kuku.remote.showHudStats.v1";

interface MouseBtnCoord {
  xPct: number;
  yPct: number;
}

interface SavedMouseBtnLayout {
  portrait: { left: MouseBtnCoord; right: MouseBtnCoord };
  landscape: { left: MouseBtnCoord; right: MouseBtnCoord };
}

const DEFAULT_MOUSE_BTN_LAYOUT: SavedMouseBtnLayout = {
  portrait: {
    left: { xPct: 38, yPct: 79 },
    right: { xPct: 62, yPct: 79 },
  },
  landscape: {
    left: { xPct: 70, yPct: 78 },
    right: { xPct: 81, yPct: 78 },
  },
};

function loadSavedMouseBtnLayout(): SavedMouseBtnLayout {
  if (typeof window === "undefined") return DEFAULT_MOUSE_BTN_LAYOUT;
  try {
    const raw = window.localStorage.getItem(MOUSE_BTN_POS_KEY);
    if (!raw) return DEFAULT_MOUSE_BTN_LAYOUT;
    const p = JSON.parse(raw) as Partial<SavedMouseBtnLayout>;
    const clampPt = (pt: Partial<MouseBtnCoord> | undefined, fb: MouseBtnCoord): MouseBtnCoord => ({
      xPct: typeof pt?.xPct === "number" ? Math.min(92, Math.max(8, pt.xPct)) : fb.xPct,
      yPct: typeof pt?.yPct === "number" ? Math.min(86, Math.max(10, pt.yPct)) : fb.yPct,
    });
    return {
      portrait: {
        left: clampPt(p.portrait?.left, DEFAULT_MOUSE_BTN_LAYOUT.portrait.left),
        right: clampPt(p.portrait?.right, DEFAULT_MOUSE_BTN_LAYOUT.portrait.right),
      },
      landscape: {
        left: clampPt(p.landscape?.left, DEFAULT_MOUSE_BTN_LAYOUT.landscape.left),
        right: clampPt(p.landscape?.right, DEFAULT_MOUSE_BTN_LAYOUT.landscape.right),
      },
    };
  } catch {
    return DEFAULT_MOUSE_BTN_LAYOUT;
  }
}

function saveMouseBtnLayout(next: SavedMouseBtnLayout): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(MOUSE_BTN_POS_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
}

function KukuMouseIcon({ highlight }: { highlight: "left" | "right" | "middle" }) {
  return (
    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <rect x="5.5" y="2.5" width="13" height="19" rx="6.5" fill="rgba(228,228,231,0.78)" />
      {highlight === "left" && (
        <path
          d="M12 2.5 C8.41 2.5 5.5 5.41 5.5 9 V11 H12 V2.5 Z"
          fill="#6366f1"
        />
      )}
      {highlight === "right" && (
        <path
          d="M12 2.5 C15.59 2.5 18.5 5.41 18.5 9 V11 H12 V2.5 Z"
          fill="#6366f1"
        />
      )}
      {highlight === "middle" && (
        <rect x="10.6" y="4.8" width="2.8" height="5.6" rx="1.4" fill="#22d3ee" />
      )}
      <line x1="5.5" y1="11" x2="18.5" y2="11" stroke="rgba(24,24,27,0.45)" strokeWidth="1" />
      <line x1="12" y1="2.5" x2="12" y2="11" stroke="rgba(24,24,27,0.45)" strokeWidth="1" />
    </svg>
  );
}

/**
 * Crisp, compact macOS-proportioned virtual cursor (`14px` arrow instead of oversized `22px`).
 */
function VirtualCursorGraphic({ cssCursor }: { cssCursor: string }) {
  if (cssCursor === "text") {
    return (
      <svg
        width="13"
        height="16"
        viewBox="0 0 20 24"
        style={{
          transform: "translate(-6.5px, -8px)",
          filter: "drop-shadow(0 1px 1.8px rgba(0,0,0,0.92))",
        }}
      >
        <path
          d="M6 3 H14 M10 3 V21 M6 21 H14"
          stroke="#ffffff"
          strokeWidth="2.4"
          strokeLinecap="round"
        />
        <path
          d="M6 3 H14 M10 3 V21 M6 21 H14"
          stroke="#111827"
          strokeWidth="1.0"
          strokeLinecap="round"
        />
      </svg>
    );
  }
  if (cssCursor === "pointer") {
    return (
      <svg
        width="15"
        height="15"
        viewBox="0 0 24 24"
        style={{
          transform: "translate(-4px, -1.5px)",
          filter: "drop-shadow(0 1px 2px rgba(0,0,0,0.88))",
        }}
      >
        <path
          d="M9 2.5a1.5 1.5 0 0 1 1.5 1.5v5.2h1.2a1.4 1.4 0 0 1 1.4 1.2h1.1a1.4 1.4 0 0 1 1.4 1.3h1a1.4 1.4 0 0 1 1.4 1.4v3.4c0 2.8-2.2 5-5 5h-2.2c-2.1 0-3.9-1.2-4.7-3.1l-1.9-4.3a1.4 1.4 0 0 1 2.5-1.2l.8 1.6V4A1.5 1.5 0 0 1 9 2.5Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.6"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      style={{
        transform: "translate(-1.5px, -1px)",
        filter: "drop-shadow(0 1px 2px rgba(0,0,0,0.92))",
      }}
    >
      <path
        d="M3 2 L3 19 L8 14.5 L11.5 21 L14 19.7 L10.6 13.3 L17.2 13.3 Z"
        fill="#ffffff"
        stroke="#111827"
        strokeWidth="1.7"
        strokeLinejoin="round"
      />
    </svg>
  );
}

export function RemoteStageView(props: RemoteStageViewProps) {
  const {
    t,
    wallEntries,
    singleWindowMode = false,
    activeHost,
    activeTarget,
    streamStats,
    hasFirstFrame,
    streamStale,
    setStreamStale,
    activeKeymap,
    presets = [],
    onToggleKeymapMaster,
    onSelectPreset,
    keyboardInsetPx,
    softKeyboardVisible = false,
    quickTextInput,
    setQuickTextInput,
    canvasRef,
    stageBoxRef,
    stageWrapRef,
    onCanvasPointer,
    onCanvasWheel,
    onDesktopRightClick,
    onFloatingMouseButton,
    onFloatingWheelDelta,
    qualityPreset = "auto",
    onChangeQualityPreset,
    targetFps = 60,
    onChangeTargetFps,
    customBitrateMbps = null,
    onApplyStreamQuality,
    sessionTrafficBytes = 0,
    liveRttMs = 0,
    udpFastActive = false,
    activeCodecLabel = "HEVC / H.264",
    liveSpeedKbps = 0,
    autoEquilibriumTier = 1,
    pipelineDiag,
    relativeMouseLocked = false,
    onToggleRelativeMouse,
    remoteCursorCss = "default",
    autoClipboard = false,
    onToggleAutoClipboard,
    onSendKeyCombo,
    gamepadConnected = false,
    desktopTouchMode = "trackpad",
    onChangeDesktopTouchMode,
    viewport = { zoom: 1, panX: 0, panY: 0 },
    onResetViewport,
    virtualCursor,
    virtualCursorDomRef,
    pointerSpeed = 1.3,
    onChangePointerSpeed,
    autoHideCursor = true,
    onToggleAutoHideCursor,
    viewOnlyMode = false,
    onToggleViewOnlyMode,
    cssRotated90 = false,
    onToggleRotateScreen,
    rightClickModeHeld = false,
    onRightClickModeHold,
    onModifierHold,
    hostMuted = false,
    onToggleHostMuted,
    restoreSoundOnExit = true,
    onToggleRestoreSoundOnExit,
    blackoutEnabled = false,
    onToggleBlackout,
    lockHostOnExit = false,
    onToggleLockHostOnExit,
    autoUnlockEnabled = false,
    autoUnlockPassword = "",
    onChangeAutoUnlock,
    onTriggerAutoUnlockNow,
    forceSafeRelay = false,
    onToggleForceSafeRelay,
    onEnterMiniWindow,
    onOpenFileTransfer,
    onDisconnectSession,
    smartMacWinMap = true,
    onToggleSmartMacWinMap,
    stickyModifiers = 0,
    onToggleStickyModifier,
    onSetStickyModifiers,
    onTapVirtualHidKey,
    onDirectText,
    onSelectTarget,
    onRemoveFromWall,
    onStartTarget,
    onStopTarget,
    onReconnect,
    reconnectStatus = null,
    onRetryReconnectNow,
    onSendNav,
    onSendText,
    onPushClipboard,
    onPullClipboard,
    onBackToDevices,
    stageBackHandlerRef,
  } = props;

  const [toolbarCollapsed, setToolbarCollapsed] = useState(false);
  const [keybarOpen, setKeybarOpen] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);

  // Mobile KuKu states
  const [mobileKeyboardOpen, setMobileKeyboardOpen] = useState(false);
  const [keyboardObstaclePx, setKeyboardObstaclePx] = useState(0);
  const [mobileActionsOpen, setMobileActionsOpen] = useState(false);
  const [floatingMouseVisible, setFloatingMouseVisible] = useState(true);
  const [micEnabled, setMicEnabled] = useState(false);
  const [showMicInQuickBar, setShowMicInQuickBar] = useState(false);
  const [autoHideToolbar, setAutoHideToolbar] = useState(false);
  const [toolbarAutoHidden, setToolbarAutoHidden] = useState(false);
  const [edgeShortcutsVisible, setEdgeShortcutsVisible] = useState(true);
  const [gestureGuideOpen, setGestureGuideOpen] = useState(false);
  const [signalPopupOpen, setSignalPopupOpen] = useState(false);
  const [lagPopupOpen, setLagPopupOpen] = useState(false);
  const [showHudStats, setShowHudStats] = useState<boolean>(() => {
    if (typeof window === "undefined") return false;
    try {
      return window.localStorage.getItem(SHOW_HUD_STATS_KEY) === "1";
    } catch {
      return false;
    }
  });

  const handleToggleShowHudStats = () => {
    setShowHudStats((prev) => {
      const next = !prev;
      try {
        window.localStorage.setItem(SHOW_HUD_STATS_KEY, next ? "1" : "0");
      } catch {
        // ignore storage quota
      }
      return next;
    });
  };

  useEffect(() => {
    if (!stageBackHandlerRef) return;
    stageBackHandlerRef.current = () => {
      if (signalPopupOpen || lagPopupOpen) {
        setSignalPopupOpen(false);
        setLagPopupOpen(false);
        return true;
      }
      if (gestureGuideOpen) {
        setGestureGuideOpen(false);
        return true;
      }
      if (mobileActionsOpen) {
        setMobileActionsOpen(false);
        return true;
      }
      if (mobileKeyboardOpen) {
        setMobileKeyboardOpen(false);
        setKeyboardObstaclePx(0);
        return true;
      }
      return false;
    };
    return () => {
      stageBackHandlerRef.current = null;
    };
  }, [
    stageBackHandlerRef,
    signalPopupOpen,
    lagPopupOpen,
    gestureGuideOpen,
    mobileActionsOpen,
    mobileKeyboardOpen,
  ]);
  const [isNativeLandscape, setIsNativeLandscape] = useState(() =>
    typeof window !== "undefined" ? window.innerWidth > window.innerHeight : false
  );

  const [leftBtnHeld, setLeftBtnHeld] = useState(false);
  const [rightBtnHeld, setRightBtnHeld] = useState(false);
  const [midBtnHeld, setMidBtnHeld] = useState(false);
  const [mouseBtnLayout, setMouseBtnLayout] = useState<SavedMouseBtnLayout>(() =>
    loadSavedMouseBtnLayout()
  );
  const [draggingMouseBtn, setDraggingMouseBtn] = useState<"left" | "right" | null>(null);
  const mouseBtnGestureRef = useRef<{
    which: "left" | "right" | null;
    pointerId: number;
    downAt: number;
    startClientX: number;
    startClientY: number;
    startXPct: number;
    startYPct: number;
    repositioning: boolean;
  }>({
    which: null,
    pointerId: -1,
    downAt: 0,
    startClientX: 0,
    startClientY: 0,
    startXPct: 0,
    startYPct: 0,
    repositioning: false,
  });
  const floatingLayerRef = useRef<HTMLDivElement | null>(null);
  const [wheelThumbOffsetPx, setWheelThumbOffsetPx] = useState(0);
  const wheelDragRef = useRef<{ active: boolean; lastY: number; startY: number }>({
    active: false,
    lastY: 0,
    startY: 0,
  });

  useEffect(() => {
    const onResize = () => {
      setIsNativeLandscape(window.innerWidth > window.innerHeight);
    };
    window.addEventListener("resize", onResize, { passive: true });
    return () => window.removeEventListener("resize", onResize);
  }, []);

  const isTargetRunning =
    activeTarget?.status === "running" || activeTarget?.status === "online";
  const isDesktopTarget = Boolean(
    activeTarget &&
      (activeTarget.capabilities.desktop ||
        activeTarget.capabilities.node_kind === "windows_desktop" ||
        activeTarget.capabilities.node_kind === "mac_os_desktop" ||
        activeTarget.capabilities.node_kind === "linux_desktop")
  );
  const isMacTarget = activeTarget?.capabilities.node_kind === "mac_os_desktop";
  const isLandscapeStage = isNativeLandscape || cssRotated90;

  // Show interactive 3-step KuKu Gesture Guide once on first mobile desktop session
  useEffect(() => {
    if (!hasFirstFrame || !isDesktopTarget || typeof window === "undefined") return;
    const isMobile =
      window.matchMedia("(max-width: 900px)").matches ||
      /android|iphone|ipad/i.test(navigator.userAgent);
    if (!isMobile) return;
    if (!window.localStorage.getItem(GUIDE_SEEN_KEY)) {
      window.localStorage.setItem(GUIDE_SEEN_KEY, "1");
      setGestureGuideOpen(true);
    }
  }, [hasFirstFrame, isDesktopTarget]);

  // Auto-hide 4-button bar after 4s idle when `autoHideToolbar` is enabled
  useEffect(() => {
    if (!autoHideToolbar || mobileKeyboardOpen || mobileActionsOpen) {
      setToolbarAutoHidden(false);
      return;
    }
    const id = window.setTimeout(() => setToolbarAutoHidden(true), 4000);
    return () => window.clearTimeout(id);
  }, [autoHideToolbar, mobileKeyboardOpen, mobileActionsOpen, toolbarAutoHidden]);

  const toggleFullscreen = () => {
    if (typeof document === "undefined") return;
    if (!document.fullscreenElement) {
      void document.documentElement
        .requestFullscreen?.()
        .then(() => setIsFullscreen(true))
        .catch(() => {});
    } else {
      void document
        .exitFullscreen?.()
        .then(() => setIsFullscreen(false))
        .catch(() => {});
    }
  };

  // Combine current host's targets (e.g. Display 1 / Display 2) with wallEntries for easy switching
  const switchableTargets: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }> = (() => {
    const map = new Map<string, { host: ConnectedHostView; target: RemoteTargetSummary }>();
    if (activeHost) {
      for (const tg of activeHost.targets) {
        map.set(`${activeHost.host_id}:${tg.id}`, { host: activeHost, target: tg });
      }
    }
    for (const item of wallEntries) {
      map.set(`${item.host.host_id}:${item.target.id}`, item);
    }
    return Array.from(map.values());
  })();

  return (
    <main
      className={`kr-stage-main${isLandscapeStage ? " kr-landscape-mode" : ""}${
        cssRotated90 ? " kr-css-rotated-90" : ""
      }`}
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        background: "var(--bg-stage-grad)",
        display: "flex",
        flexDirection: "column",
        position: "relative",
      }}
    >
      {/* Desktop Top Switcher Bar (hidden on mobile immersive session via .kr-stage-desktop-topbar) */}
      {(singleWindowMode ? activeTarget != null : wallEntries.length > 0) && (
        <div
          className="kr-stage-desktop-topbar"
          style={{
            minHeight: 42,
            padding: "6px 12px",
            borderBottom: "1px solid var(--border-subtle)",
            background: "var(--bg-chrome)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
            overflowX: "auto",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 6, overflowX: "auto" }}>
            {singleWindowMode && activeHost && activeTarget ? (
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span style={{ fontSize: 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
                  {activeTarget.name}
                </span>
                <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                  {activeHost.host_name}
                </span>
              </div>
            ) : (
              wallEntries.map(({ host: h, target: tg }) => {
                const selected = activeHost?.host_id === h.host_id && activeTarget?.id === tg.id;
                return (
                  <div
                    key={`${h.host_id}:${tg.id}`}
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      borderRadius: 9,
                      background: selected ? "var(--accent-btn-grad)" : "var(--bg-elevated)",
                      color: selected ? "#fff" : "var(--text-primary)",
                      border: `1px solid ${selected ? "transparent" : "var(--border-subtle)"}`,
                    }}
                  >
                    <button
                      type="button"
                      style={{
                        height: 28,
                        padding: "0 8px 0 10px",
                        fontSize: 12,
                        fontWeight: 600,
                        background: "transparent",
                        border: "none",
                        color: "inherit",
                        cursor: "pointer",
                      }}
                      onClick={() => onSelectTarget(h, tg)}
                    >
                      {tg.name}
                    </button>
                    <button
                      type="button"
                      title={t("stage.removeFromWall")}
                      aria-label={t("stage.removeFromWall")}
                      style={{
                        height: 28,
                        padding: "0 8px 0 2px",
                        fontSize: 12,
                        background: "transparent",
                        border: "none",
                        color: "inherit",
                        opacity: 0.78,
                        cursor: "pointer",
                      }}
                      onClick={() => onRemoveFromWall(h.host_id, tg.id)}
                    >
                      ×
                    </button>
                  </div>
                );
              })
            )}
          </div>
          {activeHost && activeTarget && (
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0, fontSize: 11.5, color: "var(--text-secondary)" }}>
              {gamepadConnected && (
                <span className="kr-status-pill online">{t("stage.gamepadActiveBadge")}</span>
              )}
              {isDesktopTarget && viewport.zoom > 1.01 && onResetViewport && (
                <button
                  type="button"
                  className="kr-btn"
                  title={t("stage.zoomResetTitle")}
                  style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 8px" }}
                  onClick={onResetViewport}
                >
                  {Math.round(viewport.zoom * 100)}% ↺
                </button>
              )}
              {isTargetRunning && (onApplyStreamQuality || onChangeQualityPreset) && (
                <select
                  aria-label="quality"
                  className="kr-input"
                  value={qualityPreset}
                  onChange={(e) => {
                    const next = e.target.value as StreamQualityPreset;
                    if (onApplyStreamQuality) {
                      onApplyStreamQuality(next, null);
                    } else if (onChangeQualityPreset) {
                      onChangeQualityPreset(next);
                    }
                  }}
                  style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5, width: "auto" }}
                >
                  <option value="auto">{t("stage.qualityAuto")}</option>
                  <option value="ultra">{t("stage.qualityUltra")}</option>
                  <option value="balanced">{t("stage.qualityBalanced")}</option>
                  <option value="smooth">{t("stage.qualitySmooth")}</option>
                  <option value="low">{t("stage.qualityLow")}</option>
                  <option value="ultra_low">{t("stage.qualityUltraLow")}</option>
                </select>
              )}
              {isTargetRunning && onChangeTargetFps && (
                <select
                  aria-label="fps-cap"
                  className="kr-input"
                  value={String(targetFps)}
                  onChange={(e) => onChangeTargetFps(Number(e.target.value))}
                  style={{ height: 26, minHeight: 26, padding: "0 6px", fontSize: 11.5, width: "auto" }}
                >
                  {[15, 30, 60, 90, 144].map((fpsVal) => (
                    <option key={fpsVal} value={String(fpsVal)}>
                      {t("stage.fpsCapOption", { fps: fpsVal })}
                    </option>
                  ))}
                </select>
              )}
              {isTargetRunning && onApplyStreamQuality && (
                <select
                  aria-label="custom-bitrate"
                  className="kr-input"
                  value={customBitrateMbps != null ? String(customBitrateMbps) : ""}
                  onChange={(e) => {
                    const raw = e.target.value;
                    onApplyStreamQuality(qualityPreset, raw === "" ? null : Number(raw));
                  }}
                  style={{ height: 26, minHeight: 26, padding: "0 6px", fontSize: 11.5, width: "auto" }}
                >
                  <option value="">{t("stage.bitrateAuto")}</option>
                  <option value="0.2">200 Kbps</option>
                  <option value="0.5">500 Kbps</option>
                  <option value="1">1 Mbps</option>
                  <option value="2">2 Mbps</option>
                  <option value="6">6 Mbps</option>
                  <option value="15">15 Mbps</option>
                  <option value="25">25 Mbps</option>
                </select>
              )}
              {showHudStats && hasFirstFrame && activeHost?.connected && (
                <span
                  className="kr-status-pill"
                  title={
                    pipelineDiag
                      ? `${t("kuku.netPipelineStages")}: ${pipelineDiag.captureMs.toFixed(1)} / ${pipelineDiag.encodeMs.toFixed(1)} / ${pipelineDiag.pacerMs.toFixed(1)} / ${pipelineDiag.decodeMs.toFixed(1)} ms · ${
                          pipelineDiag.fecActive
                            ? t("kuku.netFecActive", { count: pipelineDiag.fecRecovered })
                            : pipelineDiag.fecRecovered > 0
                            ? t("kuku.netFecStandbyRecovered", { count: pipelineDiag.fecRecovered })
                            : t("kuku.netFecSuppressed")
                        }`
                      : undefined
                  }
                  style={{
                    background: udpFastActive ? "rgba(16, 185, 129, 0.14)" : "rgba(148, 163, 184, 0.14)",
                    color: udpFastActive ? "#34d399" : "var(--text-secondary)",
                    borderColor: udpFastActive ? "rgba(52, 211, 153, 0.35)" : "var(--border-subtle)",
                    fontVariantNumeric: "tabular-nums",
                  }}
                >
                  {udpFastActive ? t("stage.udpFastBadge") : t("stage.tcpRelayBadge")}
                  {" · "}
                  {activeCodecLabel}
                  {" · "}
                  {liveSpeedKbps <= 1
                    ? t("stage.idleZeroSpeed")
                    : liveSpeedKbps >= 1024
                    ? `${(liveSpeedKbps / 1000).toFixed(1)} Mbps`
                    : `${Math.max(1, Math.round(liveSpeedKbps / 8))} KB/s`}
                  {liveRttMs > 0 ? ` · ${Math.round(liveRttMs)}ms` : ""}
                </span>
              )}
              {isDesktopTarget && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 8px" }}
                  onClick={toggleFullscreen}
                >
                  {isFullscreen ? t("stage.exitFullscreenBtn") : t("stage.fullscreenBtn")}
                </button>
              )}
              {singleWindowMode &&
                onStopTarget &&
                isTargetRunning &&
                activeTarget.capabilities.android?.supports_vm_lifecycle && (
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 10px" }}
                    onClick={() => onStopTarget(activeHost.host_id, activeTarget.id)}
                  >
                    {t("hosts.stopTarget")}
                  </button>
                )}
              <button
                type="button"
                className="kr-btn"
                title={t("kuku.showHudStatsTitle")}
                style={{
                  height: 26,
                  minHeight: 26,
                  fontSize: 11.5,
                  padding: "0 8px",
                  borderColor: showHudStats ? "rgba(56, 189, 248, 0.45)" : undefined,
                  color: showHudStats ? "#38bdf8" : undefined,
                }}
                onClick={handleToggleShowHudStats}
              >
                {showHudStats ? "FPS: ON" : "FPS"}
              </button>
              {showHudStats && (
                <span className={`kr-status-pill ${isTargetRunning ? "online" : "offline"}`}>
                  {streamStats.fps > 0
                    ? t("stage.fpsBadge", {
                        fps: streamStats.fps,
                        w: streamStats.w || activeTarget.resolution[0],
                        h: streamStats.h || activeTarget.resolution[1],
                      })
                    : hasFirstFrame && activeHost?.connected
                    ? t("stage.idleReadyBadge", {
                        w: streamStats.w || activeTarget.resolution[0],
                        h: streamStats.h || activeTarget.resolution[1],
                      })
                    : isTargetRunning
                    ? t("hosts.onlineLabel")
                    : t("hosts.nodeOffline")}
                </span>
              )}
            </div>
          )}
        </div>
      )}

      {activeHost && activeTarget ? (
        (() => {
          const frameW = Math.max(1, streamStats.w || activeTarget.resolution[0] || 1920);
          const frameH = Math.max(1, streamStats.h || activeTarget.resolution[1] || 1080);
          const isStopped = activeTarget.status === "stopped" || activeTarget.status === "failed";
          const isStarting = activeTarget.status === "starting";
          const isAutoReconnecting = Boolean(
            reconnectStatus && (reconnectStatus.active || reconnectStatus.exhausted)
          );
          const showPreFrameCard = (isStopped || !hasFirstFrame) && !isAutoReconnecting;
          const effectiveObstaclePx = mobileKeyboardOpen
            ? Math.max(keyboardObstaclePx, keyboardInsetPx)
            : keyboardInsetPx;

          return (
            <>
              {/* Full-Screen Viewport Surface: acts as a full-bleed trackpad & pinch-zoom area on mobile */}
              <div
                ref={stageWrapRef}
                className="kr-stage-viewport-wrap"
                style={{
                  position: "relative",
                  paddingBottom:
                    effectiveObstaclePx > 0 && !cssRotated90
                      ? `${effectiveObstaclePx}px`
                      : mobileKeyboardOpen && cssRotated90 && effectiveObstaclePx > keyboardInsetPx
                      ? `${effectiveObstaclePx - keyboardInsetPx}px`
                      : undefined,
                  paddingRight:
                    keyboardInsetPx > 0 && cssRotated90 ? `${keyboardInsetPx}px` : undefined,
                  transition: "padding 0.18s cubic-bezier(0.22, 1, 0.36, 1)",
                }}
                onPointerDown={(e) => {
                  if (toolbarAutoHidden) setToolbarAutoHidden(false);
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest("button, input, textarea, select, .kr-kuku-floating-ctl")) {
                    return;
                  }
                  onCanvasPointer("down", e);
                }}
                onPointerMove={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest(".kr-kuku-floating-ctl")) return;
                  onCanvasPointer("move", e);
                }}
                onPointerUp={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest(".kr-kuku-floating-ctl")) return;
                  onCanvasPointer("up", e);
                }}
                onPointerCancel={(e) => onCanvasPointer("up", e)}
                onWheel={(e) => onCanvasWheel?.(e)}
                onContextMenu={(e) => {
                  if (isDesktopTarget) e.preventDefault();
                }}
              >
                {/* Mobile Minimal Translucent Top HUD: Row 1 = Back Pill ONLY; Row 2 (shifted down) = Signal Button + Conditional Lag Warning Button */}
                {(() => {
                  const effRtt = liveRttMs > 0 ? Math.round(liveRttMs) : activeHost.rtt_ms || 0;
                  const isNetworkLagging = Boolean(
                    activeHost.connected &&
                      hasFirstFrame &&
                      (streamStale ||
                        effRtt >= 180 ||
                        autoEquilibriumTier >= 3 ||
                        pipelineDiag?.sessionState === "degraded")
                  );
                  const signalBars: 1 | 2 | 3 =
                    !activeHost.connected || streamStale || effRtt >= 220 || autoEquilibriumTier >= 4
                      ? 1
                      : isNetworkLagging || effRtt >= 95 || autoEquilibriumTier >= 2
                      ? 2
                      : 3;
                  const signalColor =
                    signalBars === 1 ? "#ef4444" : signalBars === 2 ? "#f59e0b" : "#22c55e";
                  const liveSpeedText =
                    liveSpeedKbps <= 1
                      ? t("kuku.netIdleZeroSpeed")
                      : liveSpeedKbps >= 1024
                      ? `${(liveSpeedKbps / 1000).toFixed(1)} Mbps`
                      : `${Math.max(1, Math.round(liveSpeedKbps / 8))} KB/s`;
                  const transportText = udpFastActive
                    ? t("kuku.signalDualChannelUdp")
                    : activeHost.transport_kind === "direct_p2p"
                    ? t("stage.transportDirect")
                    : t("kuku.signalDualChannelRelay");

                  return (
                    <div className="kr-kuku-top-hud" style={{ alignItems: "flex-start" }}>
                      <div
                        style={{
                          display: "flex",
                          flexDirection: "column",
                          alignItems: "flex-start",
                          gap: 8,
                          position: "relative",
                          minWidth: 0,
                        }}
                      >
                        {/* Row 1: Dedicated Back Pill (never squeezed by signal or lag icons) */}
                        <button
                          type="button"
                          className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                          style={{ flexShrink: 0 }}
                          onClick={onBackToDevices}
                        >
                          <span style={{ fontSize: 13, lineHeight: 1 }}>‹</span>
                          <span
                            style={{
                              maxWidth: 126,
                              overflow: "hidden",
                              textOverflow: "ellipsis",
                              whiteSpace: "nowrap",
                            }}
                          >
                            {activeHost.host_name}
                          </span>
                          {showHudStats && (
                            <>
                              <span
                                style={{
                                  width: 5,
                                  height: 5,
                                  borderRadius: 999,
                                  background: signalColor,
                                }}
                              />
                              <span style={{ color: "#67e8f9", fontVariantNumeric: "tabular-nums" }}>
                                {streamStats.fps}fps
                                {liveSpeedKbps > 0
                                  ? ` · ${
                                      liveSpeedKbps >= 1024
                                        ? `${(liveSpeedKbps / 1024).toFixed(1)}M`
                                        : `${Math.max(1, Math.round(liveSpeedKbps / 8))}KB/s`
                                    }`
                                  : ""}
                                {effRtt > 0 ? ` · ${effRtt}ms` : ""}
                              </span>
                            </>
                          )}
                        </button>

                        {/* Row 2 (shifted down below Back): Signal Button (click -> RTT & FPS) + Lag Button (shown ONLY when lagging; click -> Lag Notice) */}
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <button
                            type="button"
                            aria-label="Network Signal"
                            className="kr-kuku-floating-ctl"
                            onClick={() => {
                              setLagPopupOpen(false);
                              setSignalPopupOpen((v) => !v);
                            }}
                            style={{
                              pointerEvents: "auto",
                              width: 28,
                              height: 28,
                              padding: 0,
                              borderRadius: 7,
                              border: signalPopupOpen
                                ? "1px solid rgba(103, 232, 249, 0.55)"
                                : "1px solid rgba(255, 255, 255, 0.14)",
                              background: "rgba(24, 26, 34, 0.8)",
                              backdropFilter: "blur(10px)",
                              WebkitBackdropFilter: "blur(10px)",
                              display: "inline-flex",
                              alignItems: "flex-end",
                              justifyContent: "center",
                              gap: 2.5,
                              paddingBottom: 6,
                              cursor: "pointer",
                              flexShrink: 0,
                            }}
                          >
                            <span
                              style={{
                                width: 3.5,
                                height: 6,
                                borderRadius: 1.5,
                                background: signalBars >= 1 ? signalColor : "rgba(255,255,255,0.22)",
                              }}
                            />
                            <span
                              style={{
                                width: 3.5,
                                height: 10,
                                borderRadius: 1.5,
                                background: signalBars >= 2 ? signalColor : "rgba(255,255,255,0.22)",
                              }}
                            />
                            <span
                              style={{
                                width: 3.5,
                                height: 14,
                                borderRadius: 1.5,
                                background: signalBars >= 3 ? signalColor : "rgba(255,255,255,0.22)",
                              }}
                            />
                          </button>

                          {isNetworkLagging && (
                            <button
                              type="button"
                              aria-label="Network Latency Notice"
                              className="kr-kuku-floating-ctl"
                              onClick={() => {
                                setSignalPopupOpen(false);
                                setLagPopupOpen((v) => !v);
                              }}
                              style={{
                                pointerEvents: "auto",
                                width: 28,
                                height: 28,
                                padding: 0,
                                borderRadius: 999,
                                border: "1.5px solid rgba(255, 255, 255, 0.28)",
                                background: "linear-gradient(135deg, #f59e0b 0%, #ea580c 100%)",
                                boxShadow: "0 4px 12px rgba(234, 88, 12, 0.42)",
                                display: "inline-flex",
                                alignItems: "center",
                                justifyContent: "center",
                                position: "relative",
                                cursor: "pointer",
                                flexShrink: 0,
                              }}
                            >
                              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="#ffffff" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                                <circle cx="12" cy="12" r="9" />
                                <line x1="3.6" y1="9" x2="20.4" y2="9" />
                                <line x1="3.6" y1="15" x2="20.4" y2="15" />
                                <path d="M11.5 3a15 15 0 0 0 0 18" />
                                <path d="M12.5 3a15 15 0 0 1 0 18" />
                              </svg>
                              <span
                                style={{
                                  position: "absolute",
                                  right: -3,
                                  bottom: -3,
                                  width: 13,
                                  height: 13,
                                  borderRadius: 999,
                                  background: "#ea580c",
                                  border: "1.5px solid #ffffff",
                                  color: "#ffffff",
                                  fontSize: 9,
                                  fontWeight: 800,
                                  lineHeight: "10px",
                                  display: "inline-flex",
                                  alignItems: "center",
                                  justifyContent: "center",
                                }}
                              >
                                !
                              </span>
                            </button>
                          )}
                        </div>

                        {/* Popover A: Signal Button Details (Live Latency RTT + FPS + Speed + Dual-Channel Info) */}
                        {signalPopupOpen && (
                          <div
                            className="kr-kuku-floating-ctl"
                            onPointerDown={(e) => e.stopPropagation()}
                            style={{
                              pointerEvents: "auto",
                              position: "absolute",
                              top: 68,
                              left: 0,
                              width: 248,
                              maxWidth: "calc(100vw - 40px)",
                              padding: "13px 15px 11px",
                              borderRadius: 14,
                              background: "rgba(28, 30, 40, 0.95)",
                              backdropFilter: "blur(16px)",
                              WebkitBackdropFilter: "blur(16px)",
                              border: "1px solid rgba(255, 255, 255, 0.14)",
                              boxShadow: "0 16px 38px rgba(0, 0, 0, 0.62)",
                              color: "#f4f4f5",
                              display: "flex",
                              flexDirection: "column",
                              gap: 8,
                              zIndex: 32,
                            }}
                          >
                            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                              <span style={{ fontSize: 13, fontWeight: 700, display: "inline-flex", alignItems: "center", gap: 6 }}>
                                <span style={{ width: 8, height: 8, borderRadius: 999, background: signalColor }} />
                                {t("kuku.signalPopupTitle")}
                              </span>
                              <span style={{ fontSize: 11.5, color: "rgba(161, 161, 170, 0.9)", fontVariantNumeric: "tabular-nums" }}>
                                {frameW}×{frameH}
                              </span>
                            </div>
                            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 7, fontVariantNumeric: "tabular-nums" }}>
                              <div style={{ padding: "6px 8px", borderRadius: 9, background: "rgba(255,255,255,0.06)" }}>
                                <div style={{ fontSize: 10.5, color: "rgba(161, 161, 170, 0.9)" }}>
                                  {t("kuku.signalLatencyLabel")}
                                </div>
                                <div style={{ fontSize: 14, fontWeight: 700, color: signalColor, marginTop: 2 }}>
                                  {effRtt > 0 ? `${effRtt} ms` : "< 1 ms"}
                                </div>
                              </div>
                              <div style={{ padding: "6px 8px", borderRadius: 9, background: "rgba(255,255,255,0.06)" }}>
                                <div style={{ fontSize: 10.5, color: "rgba(161, 161, 170, 0.9)" }}>
                                  {t("kuku.signalFpsLabel")}
                                </div>
                                <div style={{ fontSize: 14, fontWeight: 700, color: "#67e8f9", marginTop: 2 }}>
                                  {streamStats.fps > 0 ? `${streamStats.fps} FPS` : "0 FPS"}
                                </div>
                              </div>
                            </div>
                            <div style={{ fontSize: 11.5, color: "rgba(212, 212, 216, 0.9)", display: "flex", justifyContent: "space-between", fontVariantNumeric: "tabular-nums" }}>
                              <span>{t("kuku.signalSpeedLabel")}</span>
                              <strong>{liveSpeedText}</strong>
                            </div>
                            <div style={{ fontSize: 11, color: "rgba(161, 161, 170, 0.92)", display: "flex", justifyContent: "space-between" }}>
                              <span>{t("kuku.signalChannelLabel")}</span>
                              <span>{transportText}</span>
                            </div>
                            <div style={{ display: "flex", justifyContent: "flex-end", marginTop: 2 }}>
                              <button
                                type="button"
                                onClick={() => setSignalPopupOpen(false)}
                                style={{
                                  height: 30,
                                  padding: "0 20px",
                                  borderRadius: 999,
                                  border: "none",
                                  background: "rgba(255, 255, 255, 0.16)",
                                  color: "#ffffff",
                                  fontSize: 12.5,
                                  fontWeight: 600,
                                  cursor: "pointer",
                                }}
                              >
                                {t("kuku.gotItBtn")}
                              </button>
                            </div>
                          </div>
                        )}

                        {/* Popover B: Network Lag Button Notice (Only when lagging & clicked) */}
                        {lagPopupOpen && isNetworkLagging && (
                          <div
                            className="kr-kuku-floating-ctl"
                            onPointerDown={(e) => e.stopPropagation()}
                            style={{
                              pointerEvents: "auto",
                              position: "absolute",
                              top: 68,
                              left: 0,
                              width: 268,
                              maxWidth: "calc(100vw - 40px)",
                              padding: "14px 16px 12px",
                              borderRadius: 14,
                              background: "rgba(34, 36, 46, 0.95)",
                              backdropFilter: "blur(16px)",
                              WebkitBackdropFilter: "blur(16px)",
                              border: "1px solid rgba(255, 255, 255, 0.12)",
                              boxShadow: "0 16px 38px rgba(0, 0, 0, 0.62)",
                              color: "#f4f4f5",
                              display: "flex",
                              flexDirection: "column",
                              gap: 10,
                              zIndex: 32,
                            }}
                          >
                            <div style={{ fontSize: 13.5, fontWeight: 500, lineHeight: 1.52 }}>
                              {t("kuku.netHighLatencyTip")}
                            </div>
                            <div style={{ display: "flex", justifyContent: "flex-end" }}>
                              <button
                                type="button"
                                onClick={() => setLagPopupOpen(false)}
                                style={{
                                  height: 32,
                                  padding: "0 24px",
                                  borderRadius: 999,
                                  border: "none",
                                  background: "rgba(255, 255, 255, 0.16)",
                                  color: "#ffffff",
                                  fontSize: 13,
                                  fontWeight: 600,
                                  cursor: "pointer",
                                }}
                              >
                                {t("kuku.gotItBtn")}
                              </button>
                            </div>
                          </div>
                        )}
                      </div>

                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        {viewOnlyMode && (
                          <button
                            type="button"
                            className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                            onClick={onToggleViewOnlyMode}
                          >
                            <span style={{ color: "#fbbf24" }}>{t("kuku.viewOnlyHud")}</span>
                          </button>
                        )}
                        {isDesktopTarget &&
                          (viewport.zoom > 1.02 ||
                            Math.abs(viewport.panX) > 0.02 ||
                            Math.abs(viewport.panY) > 0.02) &&
                          onResetViewport && (
                            <button
                              type="button"
                              className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                              onClick={onResetViewport}
                            >
                              <span>{Math.round(viewport.zoom * 100)}%</span>
                              <span style={{ color: "#22d3ee" }}>↺</span>
                            </button>
                          )}
                      </div>
                    </div>
                  );
                })()}

                {/* Landscape Left-Edge Hold Trigger Pills (`右键模式` / `Shift` / `⌘/Ctrl`, 界面样式 13) */}
                {isDesktopTarget &&
                  hasFirstFrame &&
                  !isStopped &&
                  !viewOnlyMode &&
                  isLandscapeStage &&
                  edgeShortcutsVisible &&
                  onRightClickModeHold &&
                  onModifierHold && (
                    <LandscapeEdgeTriggers
                      t={t}
                      visible={true}
                      isMacTarget={isMacTarget}
                      rightClickModeHeld={rightClickModeHeld}
                      onRightClickModeHold={onRightClickModeHold}
                      onModifierHold={onModifierHold}
                    />
                  )}

                <div
                  ref={stageBoxRef}
                  className="kr-stage-frame-box"
                  style={{
                    width: `min(100cqw, calc(100cqh * ${frameW} / ${frameH}))`,
                    height: `min(100cqh, calc(100cqw * ${frameH} / ${frameW}))`,
                    background: hasFirstFrame && !isStopped ? "#000" : "var(--bg-surface)",
                    position: "relative",
                  }}
                >
                  <div
                    style={{
                      width: "100%",
                      height: "100%",
                      position: "relative",
                      transformOrigin: "center center",
                      transform:
                        isDesktopTarget &&
                        (viewport.zoom > 1.005 ||
                          Math.abs(viewport.panX) > 0.005 ||
                          Math.abs(viewport.panY) > 0.005)
                          ? `scale(${viewport.zoom}) translate3d(${viewport.panX * 100}%, ${viewport.panY * 100}%, 0)`
                          : undefined,
                    }}
                  >
                    <canvas
                      ref={canvasRef}
                      style={{
                        width: "100%",
                        height: "100%",
                        display: "block",
                        objectFit: "contain",
                        background: "transparent",
                        touchAction: "none",
                        cursor: isDesktopTarget && !relativeMouseLocked ? remoteCursorCss : "default",
                        opacity: hasFirstFrame && !isStopped ? 1 : 0,
                      }}
                    />
                    {isDesktopTarget &&
                      hasFirstFrame &&
                      !isStopped &&
                      virtualCursor?.visible &&
                      remoteCursorCss !== "none" && (
                        <div
                          ref={virtualCursorDomRef}
                          style={{
                            position: "absolute",
                            left: `${virtualCursor.x * 100}%`,
                            top: `${virtualCursor.y * 100}%`,
                            pointerEvents: "none",
                            zIndex: 6,
                            transform: `scale(${1 / Math.max(1, viewport.zoom)})`,
                            transformOrigin: "0 0",
                          }}
                        >
                          {virtualCursor.dragging && (
                            <div
                              style={{
                                position: "absolute",
                                left: -9,
                                top: -9,
                                width: 18,
                                height: 18,
                                borderRadius: 999,
                                border: "1.8px solid #38bdf8",
                                background: "rgba(56, 189, 248, 0.24)",
                              }}
                            />
                          )}
                          <VirtualCursorGraphic cssCursor={remoteCursorCss} />
                        </div>
                      )}
                  </div>

                  {showPreFrameCard && (
                    <div className="kr-stage-placeholder">
                      {isStopped ? (
                        <OfflineScreenArt size={52} />
                      ) : (
                        <KukuLogo size={52} />
                      )}
                      <div style={{ display: "flex", flexDirection: "column", gap: 4, alignItems: "center" }}>
                        <div style={{ fontSize: 16, fontWeight: 700, color: "var(--text-strong)" }}>
                          {activeTarget.name}
                        </div>
                        <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                          {activeHost.host_name} · {frameW}×{frameH} · {activeTarget.refresh_rate}Hz
                        </div>
                      </div>

                      {!isStopped && (
                        <div className="kr-stage-progress-track" role="progressbar" aria-label="loading">
                          <div className="kr-stage-progress-fill" />
                        </div>
                      )}

                      <div
                        style={{
                          fontSize: 12.5,
                          fontWeight: 500,
                          color: isStopped
                            ? "var(--text-muted)"
                            : streamStale
                            ? "#f59e0b"
                            : "var(--accent-text)",
                          maxWidth: 340,
                          lineHeight: 1.5,
                        }}
                      >
                        {isStopped
                          ? t("stage.stoppedOverlay")
                          : isStarting
                          ? t("stage.bootingOverlay", { name: activeTarget.name })
                          : streamStale
                          ? t("stage.reconnecting")
                          : t("stage.connectingOverlay", { name: activeTarget.name })}
                      </div>

                      {isStopped && activeTarget.capabilities.android?.supports_vm_lifecycle && (
                        <button
                          type="button"
                          className="kr-btn primary kr-kuku-floating-ctl"
                          onClick={() => onStartTarget(activeHost.host_id, activeTarget.id)}
                        >
                          {t("stage.startNowBtn")}
                        </button>
                      )}

                      {!isStopped && streamStale && (
                        <button
                          type="button"
                          className="kr-btn primary kr-kuku-floating-ctl"
                          onClick={() => {
                            setStreamStale(false);
                            onReconnect();
                          }}
                        >
                          {t("stage.reconnectBtn")}
                        </button>
                      )}
                    </div>
                  )}

                  {!showPreFrameCard && streamStale && !isAutoReconnecting && (
                    <div
                      className="kr-kuku-floating-ctl"
                      style={{
                        position: "absolute",
                        top: 40,
                        left: "50%",
                        transform: "translateX(-50%)",
                        padding: "5px 12px",
                        borderRadius: 999,
                        background: "rgba(9, 13, 22, 0.78)",
                        backdropFilter: "blur(12px)",
                        border: "1px solid var(--border-strong)",
                        color: "#f59e0b",
                        fontSize: 11.5,
                        fontWeight: 600,
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        zIndex: 18,
                        whiteSpace: "nowrap",
                      }}
                    >
                      <span>{t("stage.reconnecting")}</span>
                      <button
                        className="kr-btn"
                        style={{ height: 24, minHeight: 24, fontSize: 11, padding: "0 8px" }}
                        onClick={() => {
                          setStreamStale(false);
                          onReconnect();
                        }}
                      >
                        {t("stage.reconnectBtn")}
                      </button>
                    </div>
                  )}

                  {isAutoReconnecting && reconnectStatus && (
                    <div
                      className="kr-kuku-floating-ctl"
                      onPointerDown={(e) => e.stopPropagation()}
                      style={{
                        position: "absolute",
                        inset: 0,
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "center",
                        zIndex: 28,
                        background: hasFirstFrame ? "rgba(0, 0, 0, 0.42)" : "rgba(0, 0, 0, 0.72)",
                      }}
                    >
                      <div
                        style={{
                          minWidth: 196,
                          maxWidth: 280,
                          padding: reconnectStatus.active ? "20px 26px" : "18px 22px",
                          borderRadius: 14,
                          background: "rgba(13, 18, 28, 0.94)",
                          backdropFilter: "blur(16px)",
                          WebkitBackdropFilter: "blur(16px)",
                          border: "1px solid rgba(255, 255, 255, 0.12)",
                          boxShadow: "0 16px 40px rgba(0, 0, 0, 0.65)",
                          display: "flex",
                          flexDirection: "column",
                          alignItems: "center",
                          gap: 12,
                          textAlign: "center",
                          color: "#f8fafc",
                        }}
                      >
                        {reconnectStatus.active ? (
                          <>
                            <svg width="28" height="28" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                              <circle
                                cx="12"
                                cy="12"
                                r="9"
                                stroke="rgba(255, 255, 255, 0.16)"
                                strokeWidth="2.4"
                              />
                              <path
                                d="M21 12a9 9 0 0 0-9-9"
                                stroke="#ffffff"
                                strokeWidth="2.4"
                                strokeLinecap="round"
                              >
                                <animateTransform
                                  attributeName="transform"
                                  type="rotate"
                                  from="0 12 12"
                                  to="360 12 12"
                                  dur="0.85s"
                                  repeatCount="indefinite"
                                />
                              </path>
                            </svg>
                            <div
                              style={{
                                fontSize: 14,
                                fontWeight: 600,
                                letterSpacing: "0.01em",
                                fontVariantNumeric: "tabular-nums",
                              }}
                            >
                              {t("kuku.reconnectingAttempt", {
                                current: reconnectStatus.attempt,
                                max: reconnectStatus.maxAttempts,
                              })}
                            </div>
                          </>
                        ) : (
                          <>
                            <div style={{ fontSize: 13.5, fontWeight: 600, lineHeight: 1.45 }}>
                              {t("kuku.reconnectExhaustedTitle")}
                            </div>
                            <div style={{ display: "flex", gap: 8, width: "100%", justifyContent: "center" }}>
                              <button
                                type="button"
                                className="kr-btn primary"
                                style={{ height: 32, minHeight: 32, fontSize: 12, padding: "0 12px" }}
                                onClick={() => onRetryReconnectNow?.()}
                              >
                                {t("kuku.reconnectRetryBtn")}
                              </button>
                              <button
                                type="button"
                                className="kr-btn"
                                style={{ height: 32, minHeight: 32, fontSize: 12, padding: "0 12px" }}
                                onClick={onBackToDevices}
                              >
                                {t("kuku.reconnectExitBtn")}
                              </button>
                            </div>
                          </>
                        )}
                      </div>
                    </div>
                  )}

                  {activeKeymap && (
                    <div style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
                      {activeKeymap.bindings.map((b, idx) => {
                        const pos =
                          b.action.kind === "joystick"
                            ? { x: b.action.center_x_norm, y: b.action.center_y_norm, lbl: "WASD" }
                            : b.action.kind === "tap" ||
                              b.action.kind === "rapid_tap" ||
                              b.action.kind === "auto_click"
                            ? { x: b.action.x_norm, y: b.action.y_norm, lbl: b.trigger.replace("Key", "") }
                            : b.action.kind === "aimed_skill"
                            ? { x: b.action.origin_x_norm, y: b.action.origin_y_norm, lbl: b.trigger.replace("Key", "") }
                            : null;
                        if (!pos) return null;
                        return (
                          <div
                            key={`${b.trigger}-${idx}`}
                            style={{
                              position: "absolute",
                              left: `${pos.x * 100}%`,
                              top: `${pos.y * 100}%`,
                              transform: "translate(-50%, -50%)",
                              padding: "3px 7px",
                              borderRadius: 999,
                              background: "rgba(99, 102, 241, 0.32)",
                              border: "1px solid rgba(103, 232, 249, 0.72)",
                              color: "#eff6ff",
                              fontSize: 10.5,
                              fontWeight: 700,
                            }}
                          >
                            {pos.lbl}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>

                {/* KuKu-Remote Translucent Floating Mouse Buttons & Vertical Wheel Strip */}
                {isDesktopTarget &&
                  hasFirstFrame &&
                  !isStopped &&
                  !viewOnlyMode &&
                  floatingMouseVisible &&
                  !mobileKeyboardOpen && (() => {
                    const orientKey = isLandscapeStage ? "landscape" : "portrait";
                    const curPos = mouseBtnLayout[orientKey];

                    const handleMouseBtnDown = (
                      which: "left" | "right",
                      mask: number,
                      e: ReactPointerEvent<HTMLButtonElement>
                    ) => {
                      e.stopPropagation();
                      e.currentTarget.setPointerCapture?.(e.pointerId);
                      const pt = curPos[which];
                      mouseBtnGestureRef.current = {
                        which,
                        pointerId: e.pointerId,
                        downAt: performance.now(),
                        startClientX: e.clientX,
                        startClientY: e.clientY,
                        startXPct: pt.xPct,
                        startYPct: pt.yPct,
                        repositioning: false,
                      };
                      if (which === "left") setLeftBtnHeld(true);
                      else setRightBtnHeld(true);
                      navigator.vibrate?.(8);
                      onFloatingMouseButton?.(mask, true);
                    };

                    const handleMouseBtnMove = (
                      which: "left" | "right",
                      mask: number,
                      e: ReactPointerEvent<HTMLButtonElement>
                    ) => {
                      e.stopPropagation();
                      const g = mouseBtnGestureRef.current;
                      if (g.which !== which || g.pointerId !== e.pointerId) return;
                      const rawDx = e.clientX - g.startClientX;
                      const rawDy = e.clientY - g.startClientY;
                      const dist = Math.hypot(rawDx, rawDy);
                      if (!g.repositioning) {
                        // Hold >= 260ms + drag the button > 10px enters free reposition mode!
                        // Holding still keeps normal mouse-button-down for trackpad window drag.
                        if (performance.now() - g.downAt >= 260 && dist >= 10) {
                          g.repositioning = true;
                          setDraggingMouseBtn(which);
                          if (which === "left") setLeftBtnHeld(false);
                          else setRightBtnHeld(false);
                          onFloatingMouseButton?.(mask, false);
                          navigator.vibrate?.(20);
                        } else {
                          return;
                        }
                      }
                      const layerEl = floatingLayerRef.current;
                      if (!layerEl) return;
                      const rect = layerEl.getBoundingClientRect();
                      const spanW = Math.max(1, cssRotated90 ? rect.height : rect.width);
                      const spanH = Math.max(1, cssRotated90 ? rect.width : rect.height);
                      const effDx = cssRotated90 ? rawDy : rawDx;
                      const effDy = cssRotated90 ? -rawDx : rawDy;
                      const maxYPct = isLandscapeStage ? 88 : 85;
                      const maxXPct = isLandscapeStage ? 88 : 92;
                      const nextXPct = Math.min(
                        maxXPct,
                        Math.max(8, g.startXPct + (effDx / spanW) * 100)
                      );
                      const nextYPct = Math.min(
                        maxYPct,
                        Math.max(10, g.startYPct + (effDy / spanH) * 100)
                      );
                      setMouseBtnLayout((prev) => {
                        const updated: SavedMouseBtnLayout = {
                          ...prev,
                          [orientKey]: {
                            ...prev[orientKey],
                            [which]: {
                              xPct: Math.round(nextXPct * 10) / 10,
                              yPct: Math.round(nextYPct * 10) / 10,
                            },
                          },
                        };
                        saveMouseBtnLayout(updated);
                        return updated;
                      });
                    };

                    const handleMouseBtnUp = (
                      which: "left" | "right",
                      mask: number,
                      e: ReactPointerEvent<HTMLButtonElement>
                    ) => {
                      e.stopPropagation();
                      const g = mouseBtnGestureRef.current;
                      const wasRepositioning = g.which === which && g.repositioning;
                      if (g.which === which) {
                        g.which = null;
                        g.repositioning = false;
                      }
                      setDraggingMouseBtn(null);
                      if (which === "left") setLeftBtnHeld(false);
                      else setRightBtnHeld(false);
                      if (!wasRepositioning) {
                        onFloatingMouseButton?.(mask, false);
                      }
                    };

                    return (
                      <div ref={floatingLayerRef} className="kr-kuku-floating-layer">
                        <div
                          style={{
                            position: "absolute",
                            right: isLandscapeStage ? 68 : 12,
                            bottom: isLandscapeStage ? 22 : 148,
                            display: "flex",
                            alignItems: "center",
                            gap: 10,
                          }}
                        >
                          <button
                            type="button"
                            aria-label="Middle Click"
                            className={`kr-kuku-mouse-circle kr-kuku-floating-ctl ${midBtnHeld ? "pressed" : ""}`}
                            style={{ width: 42, height: 42, background: "rgba(24, 26, 34, 0.36)" }}
                            onPointerDown={(e) => {
                              e.stopPropagation();
                              e.currentTarget.setPointerCapture?.(e.pointerId);
                              setMidBtnHeld(true);
                              onFloatingMouseButton?.(0x04, true);
                            }}
                            onPointerUp={(e) => {
                              e.stopPropagation();
                              setMidBtnHeld(false);
                              onFloatingMouseButton?.(0x04, false);
                            }}
                            onPointerCancel={(e) => {
                              e.stopPropagation();
                              setMidBtnHeld(false);
                              onFloatingMouseButton?.(0x04, false);
                            }}
                          >
                            <KukuMouseIcon highlight="middle" />
                          </button>

                          <div
                            role="slider"
                            aria-label="Scroll Wheel"
                            aria-valuenow={wheelThumbOffsetPx}
                            className="kr-kuku-wheel-strip kr-kuku-floating-ctl"
                            style={{ background: "rgba(22, 24, 32, 0.36)" }}
                            onPointerDown={(e) => {
                              e.stopPropagation();
                              e.currentTarget.setPointerCapture?.(e.pointerId);
                              const coord = cssRotated90 ? -e.clientX : e.clientY;
                              wheelDragRef.current = {
                                active: true,
                                lastY: coord,
                                startY: coord,
                              };
                            }}
                            onPointerMove={(e) => {
                              e.stopPropagation();
                              if (!wheelDragRef.current.active) return;
                              const coord = cssRotated90 ? -e.clientX : e.clientY;
                              const dy = coord - wheelDragRef.current.lastY;
                              wheelDragRef.current.lastY = coord;
                              const offset = Math.max(
                                -28,
                                Math.min(28, coord - wheelDragRef.current.startY)
                              );
                              setWheelThumbOffsetPx(offset);
                              if (Math.abs(dy) >= 0.5) {
                                onFloatingWheelDelta?.(-dy * 2.4);
                              }
                            }}
                            onPointerUp={(e) => {
                              e.stopPropagation();
                              wheelDragRef.current.active = false;
                              setWheelThumbOffsetPx(0);
                            }}
                            onPointerCancel={(e) => {
                              e.stopPropagation();
                              wheelDragRef.current.active = false;
                              setWheelThumbOffsetPx(0);
                            }}
                          >
                            <div
                              className="kr-kuku-wheel-thumb"
                              style={{ transform: `translateY(${wheelThumbOffsetPx}px)` }}
                            >
                              <svg width="10" height="7" viewBox="0 0 10 7" fill="currentColor">
                                <path d="M5 0L9.5 6.5H0.5L5 0Z" />
                              </svg>
                              <div
                                style={{
                                  width: 6,
                                  height: 6,
                                  borderRadius: 999,
                                  background: "#6366f1",
                                }}
                              />
                              <svg width="10" height="7" viewBox="0 0 10 7" fill="currentColor">
                                <path d="M5 7L0.5 0.5H9.5L5 7Z" />
                              </svg>
                            </div>
                          </div>
                        </div>

                        {/* Draggable & Globally Persisted Left Mouse Button (long-press + drag to move) */}
                        <button
                          type="button"
                          aria-label="Left Click / Hold to Drag / Long-Press Move"
                          className={`kr-kuku-mouse-circle kr-kuku-floating-ctl ${
                            leftBtnHeld ? "pressed" : ""
                          } ${draggingMouseBtn === "left" ? "dragging-pos" : ""}`}
                          style={{
                            position: "absolute",
                            left: `${curPos.left.xPct}%`,
                            top: `${curPos.left.yPct}%`,
                            transform: leftBtnHeld
                              ? "translate(-50%, -50%) scale(0.93)"
                              : draggingMouseBtn === "left"
                              ? "translate(-50%, -50%) scale(1.08)"
                              : "translate(-50%, -50%)",
                            background: "rgba(24, 26, 34, 0.36)",
                          }}
                          onPointerDown={(e) => handleMouseBtnDown("left", 0x01, e)}
                          onPointerMove={(e) => handleMouseBtnMove("left", 0x01, e)}
                          onPointerUp={(e) => handleMouseBtnUp("left", 0x01, e)}
                          onPointerCancel={(e) => handleMouseBtnUp("left", 0x01, e)}
                        >
                          <KukuMouseIcon highlight="left" />
                        </button>

                        {/* Draggable & Globally Persisted Right Mouse Button (long-press + drag to move) */}
                        <button
                          type="button"
                          aria-label="Right Click / Long-Press Move"
                          className={`kr-kuku-mouse-circle kr-kuku-floating-ctl ${
                            rightBtnHeld ? "pressed" : ""
                          } ${draggingMouseBtn === "right" ? "dragging-pos" : ""}`}
                          style={{
                            position: "absolute",
                            left: `${curPos.right.xPct}%`,
                            top: `${curPos.right.yPct}%`,
                            transform: rightBtnHeld
                              ? "translate(-50%, -50%) scale(0.93)"
                              : draggingMouseBtn === "right"
                              ? "translate(-50%, -50%) scale(1.08)"
                              : "translate(-50%, -50%)",
                            background: "rgba(24, 26, 34, 0.36)",
                          }}
                          onPointerDown={(e) => handleMouseBtnDown("right", 0x02, e)}
                          onPointerMove={(e) => handleMouseBtnMove("right", 0x02, e)}
                          onPointerUp={(e) => handleMouseBtnUp("right", 0x02, e)}
                          onPointerCancel={(e) => handleMouseBtnUp("right", 0x02, e)}
                        >
                          <KukuMouseIcon highlight="right" />
                        </button>
                      </div>
                    );
                  })()}

                {/* Desktop Collapsed Toolbar Restore Pill (desktop only) */}
                {isDesktopTarget && toolbarCollapsed && (
                  <button
                    type="button"
                    className="kr-btn primary kr-hide-mobile"
                    style={{
                      position: "absolute",
                      right: 14,
                      bottom: 14,
                      zIndex: 10,
                      borderRadius: 999,
                      padding: "0 14px",
                      height: 34,
                      opacity: 0.88,
                      boxShadow: "0 6px 20px rgba(0, 0, 0, 0.35)",
                    }}
                    onClick={() => setToolbarCollapsed(false)}
                  >
                    {t("stage.toolbarExpand")}
                  </button>
                )}
              </div>

              {/* Translucent KuKu Direct IME + 2-Page Swipable PC Keyboard Dock (图 1–图 3) */}
              <MobileKeyboardDock
                t={t}
                open={mobileKeyboardOpen}
                isMacTarget={isMacTarget}
                cssRotated90={cssRotated90}
                keyboardInsetPx={keyboardInsetPx}
                softKeyboardVisible={softKeyboardVisible}
                stickyModifiers={stickyModifiers}
                onSetModifiers={(mask) => onSetStickyModifiers?.(mask)}
                onTapHidKey={(usage, mods) => onTapVirtualHidKey?.(usage, mods)}
                onDirectText={(txt) => onDirectText?.(txt)}
                onObstaclePxChange={setKeyboardObstaclePx}
                onClose={() => {
                  setMobileKeyboardOpen(false);
                  setKeyboardObstaclePx(0);
                }}
              />

              {/* KuKu-Remote Frosted-Glass 4-Slot Bar (Bottom in Portrait, Right Rail in Landscape!) */}
              {!mobileKeyboardOpen && (
                <div
                  className={`kr-kuku-bottom-bar kr-kuku-floating-ctl ${
                    toolbarAutoHidden ? "auto-hidden" : ""
                  }`}
                >
                  {isDesktopTarget ? (
                    <>
                      <button
                        type="button"
                        className="kr-kuku-bar-btn"
                        onClick={() => onSendKeyCombo?.("mission_control")}
                      >
                        <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                          <rect x="3" y="4" width="8" height="7" rx="1.5" />
                          <rect x="13" y="4" width="8" height="7" rx="1.5" />
                          <rect x="3" y="13" width="8" height="7" rx="1.5" />
                          <rect x="13" y="13" width="8" height="7" rx="1.5" />
                        </svg>
                        <span>{t("stage.mobileShowWindows")}</span>
                      </button>

                      <button
                        type="button"
                        className="kr-kuku-bar-btn"
                        onClick={() => onSendKeyCombo?.("show_desktop")}
                      >
                        <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                          <rect x="3" y="4" width="18" height="14" rx="2" />
                          <line x1="8" y1="21" x2="16" y2="21" />
                          <line x1="12" y1="18" x2="12" y2="21" />
                        </svg>
                        <span>{t("stage.mobileShowDesktop")}</span>
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="kr-kuku-bar-btn"
                        onClick={() => onSendNav("back")}
                      >
                        <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                          <polyline points="15 18 9 12 15 6" />
                        </svg>
                        <span>{t("stage.navBack")}</span>
                      </button>

                      <button
                        type="button"
                        className="kr-kuku-bar-btn"
                        onClick={() => onSendNav("home")}
                      >
                        <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                          <circle cx="12" cy="12" r="8" />
                        </svg>
                        <span>{t("stage.navHome")}</span>
                      </button>
                    </>
                  )}

                  <button
                    type="button"
                    className={`kr-kuku-bar-btn ${mobileKeyboardOpen ? "active" : ""}`}
                    onClick={() => {
                      setMobileActionsOpen(false);
                      setMobileKeyboardOpen((v) => !v);
                    }}
                  >
                    <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                      <rect x="2" y="5" width="20" height="14" rx="2" />
                      <line x1="6" y1="9" x2="6.01" y2="9" />
                      <line x1="10" y1="9" x2="10.01" y2="9" />
                      <line x1="14" y1="9" x2="14.01" y2="9" />
                      <line x1="18" y1="9" x2="18.01" y2="9" />
                      <line x1="8" y1="15" x2="16" y2="15" />
                    </svg>
                    <span>{t("stage.mobileKeyboard")}</span>
                  </button>

                  <button
                    type="button"
                    className={`kr-kuku-bar-btn ${mobileActionsOpen ? "active" : ""}`}
                    onClick={() => {
                      setMobileKeyboardOpen(false);
                      setMobileActionsOpen(true);
                    }}
                  >
                    <svg width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                      <rect x="3" y="5" width="18" height="5" rx="2.5" />
                      <circle cx="8" cy="7.5" r="1" fill="currentColor" />
                      <rect x="3" y="14" width="18" height="5" rx="2.5" />
                      <circle cx="16" cy="16.5" r="1" fill="currentColor" />
                    </svg>
                    <span>{t("stage.mobileActions")}</span>
                  </button>
                </div>
              )}

              {/* Complete KuKu-Remote Frosted Control Center (`操作` 图 4–图 11) */}
              <MobileControlCenter
                t={t}
                open={mobileActionsOpen}
                onClose={() => setMobileActionsOpen(false)}
                activeHost={activeHost}
                activeTarget={activeTarget}
                isDesktopTarget={isDesktopTarget}
                isMacTarget={isMacTarget}
                switchableTargets={switchableTargets}
                onSelectTarget={onSelectTarget}
                streamStats={streamStats}
                sessionTrafficBytes={sessionTrafficBytes}
                liveRttMs={liveRttMs}
                udpFastActive={udpFastActive}
                activeCodecLabel={activeCodecLabel}
                liveSpeedKbps={liveSpeedKbps}
                autoEquilibriumTier={autoEquilibriumTier}
                pipelineDiag={pipelineDiag}
                targetFps={targetFps}
                onChangeTargetFps={(fps) => onChangeTargetFps?.(fps)}
                qualityPreset={qualityPreset}
                customBitrateMbps={customBitrateMbps}
                onApplyStreamQuality={(preset, mbps) =>
                  onApplyStreamQuality?.(preset, mbps) ?? onChangeQualityPreset?.(preset)
                }
                desktopTouchMode={desktopTouchMode}
                onChangeDesktopTouchMode={(m) => onChangeDesktopTouchMode?.(m)}
                floatingMouseVisible={floatingMouseVisible}
                onToggleFloatingMouse={() => setFloatingMouseVisible((v) => !v)}
                pointerSpeed={pointerSpeed}
                onChangePointerSpeed={(s) => onChangePointerSpeed?.(s)}
                autoHideCursor={autoHideCursor}
                onToggleAutoHideCursor={() => onToggleAutoHideCursor?.()}
                smartMacWinMap={smartMacWinMap}
                onToggleSmartMacWinMap={() => onToggleSmartMacWinMap?.()}
                gamepadConnected={gamepadConnected}
                viewOnlyMode={viewOnlyMode}
                onToggleViewOnlyMode={() => onToggleViewOnlyMode?.()}
                landscapeRotated={isLandscapeStage}
                onToggleRotateScreen={() => onToggleRotateScreen?.()}
                hostMuted={hostMuted}
                onToggleHostMuted={() => onToggleHostMuted?.()}
                restoreSoundOnExit={restoreSoundOnExit}
                onToggleRestoreSoundOnExit={() => onToggleRestoreSoundOnExit?.()}
                blackoutEnabled={blackoutEnabled}
                onToggleBlackout={() => onToggleBlackout?.()}
                lockHostOnExit={lockHostOnExit}
                onToggleLockHostOnExit={() => onToggleLockHostOnExit?.()}
                autoUnlockEnabled={autoUnlockEnabled}
                autoUnlockPassword={autoUnlockPassword}
                onChangeAutoUnlock={(en, pwd) => onChangeAutoUnlock?.(en, pwd)}
                onTriggerAutoUnlockNow={() => onTriggerAutoUnlockNow?.()}
                micEnabled={micEnabled}
                onToggleMic={() => setMicEnabled((v) => !v)}
                showMicInQuickBar={showMicInQuickBar}
                onToggleShowMicInQuickBar={() => setShowMicInQuickBar((v) => !v)}
                autoHideToolbar={autoHideToolbar}
                onToggleAutoHideToolbar={() => setAutoHideToolbar((v) => !v)}
                showHudStats={showHudStats}
                onToggleShowHudStats={handleToggleShowHudStats}
                edgeShortcutsVisible={edgeShortcutsVisible}
                onToggleEdgeShortcuts={() => setEdgeShortcutsVisible((v) => !v)}
                forceSafeRelay={forceSafeRelay}
                onToggleForceSafeRelay={() => onToggleForceSafeRelay?.()}
                presets={presets}
                activeKeymap={activeKeymap}
                onToggleKeymapMaster={() => onToggleKeymapMaster?.()}
                onSelectPreset={(p) => onSelectPreset?.(p)}
                autoClipboard={autoClipboard}
                onToggleAutoClipboard={onToggleAutoClipboard}
                onPushClipboard={onPushClipboard}
                onPullClipboard={onPullClipboard}
                onSendKeyCombo={onSendKeyCombo}
                onSendNav={onSendNav}
                onResetViewport={onResetViewport}
                onToggleFullscreen={toggleFullscreen}
                onEnterMiniWindow={() => onEnterMiniWindow?.()}
                onOpenFileTransfer={() => onOpenFileTransfer?.()}
                onOpenGestureGuide={() => setGestureGuideOpen(true)}
                onExitKeepBackground={onBackToDevices}
                onDisconnectSession={() => onDisconnectSession?.()}
              />

              {/* 3-Step Interactive Control Guide (`操控指南` 图 12–图 14) */}
              <MobileGestureGuide
                t={t}
                open={gestureGuideOpen}
                onClose={() => setGestureGuideOpen(false)}
              />

              {/* Desktop Keybar & Bottom Toolbar (hidden on mobile via .kr-stage-desktop-*) */}
              {isDesktopTarget && keybarOpen && !toolbarCollapsed && (
                <div
                  className="kr-stage-desktop-keybar"
                  style={{
                    padding: "6px 12px",
                    borderTop: "1px solid var(--border-subtle)",
                    background: "var(--bg-elevated)",
                    display: "flex",
                    flexWrap: "wrap",
                    alignItems: "center",
                    justifyContent: "center",
                    gap: 5,
                  }}
                >
                  {onToggleStickyModifier && (
                    <>
                      {[
                        { bit: 0x01, label: "Ctrl" },
                        { bit: 0x02, label: "Shift" },
                        { bit: 0x04, label: "Alt" },
                        { bit: 0x08, label: isMacTarget ? "Cmd" : "Win" },
                      ].map((m) => (
                        <button
                          key={m.bit}
                          type="button"
                          className={`kr-btn ${(stickyModifiers & m.bit) !== 0 ? "primary" : ""}`}
                          style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                          onClick={() => onToggleStickyModifier(m.bit)}
                        >
                          {m.label}
                        </button>
                      ))}
                    </>
                  )}
                  {onTapVirtualHidKey && (
                    <>
                      {[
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
                          className="kr-btn"
                          style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                          onClick={() => onTapVirtualHidKey(k.u)}
                        >
                          {k.l}
                        </button>
                      ))}
                    </>
                  )}
                  {onSendKeyCombo && (
                    <>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                        onClick={() => onSendKeyCombo("alt_tab")}
                      >
                        {t("stage.desktopSwitchApp")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                        onClick={() => onSendKeyCombo("win_d")}
                      >
                        {t("stage.desktopShowDesktop")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                        onClick={() => onSendKeyCombo(isMacTarget ? "cmd_space" : "task_manager")}
                      >
                        {isMacTarget ? t("stage.desktopSpotlight") : t("stage.desktopTaskMgr")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn"
                        style={{ height: 28, minHeight: 28, padding: "0 9px", fontSize: 11.5 }}
                        onClick={() => onSendKeyCombo("lock_screen")}
                      >
                        {t("stage.desktopLockScreen")}
                      </button>
                    </>
                  )}
                </div>
              )}

              {(!isDesktopTarget || !toolbarCollapsed) && (
                <div
                  className="kr-stage-desktop-toolbar"
                  style={{
                    minHeight: 46,
                    padding: `6px 12px ${keyboardInsetPx > 0 ? keyboardInsetPx + 6 : 8}px`,
                    borderTop: "1px solid var(--border-subtle)",
                    background: "var(--bg-chrome)",
                    display: "flex",
                    flexWrap: "wrap",
                    alignItems: "center",
                    justifyContent: "center",
                    gap: 6,
                  }}
                >
                  {isDesktopTarget ? (
                    <>
                      {onChangeDesktopTouchMode && (
                        <button
                          type="button"
                          className={`kr-btn ${desktopTouchMode === "trackpad" ? "primary" : ""}`}
                          onClick={() =>
                            onChangeDesktopTouchMode(
                              desktopTouchMode === "trackpad" ? "touch" : "trackpad"
                            )
                          }
                        >
                          {desktopTouchMode === "trackpad"
                            ? t("stage.touchModeTrackpad")
                            : t("stage.touchModeDirect")}
                        </button>
                      )}
                      <button
                        type="button"
                        className={`kr-btn ${keybarOpen ? "active" : ""}`}
                        onClick={() => setKeybarOpen((v) => !v)}
                      >
                        {t("stage.keybarBtn")}
                      </button>
                      {onDesktopRightClick && (
                        <button className="kr-btn" onClick={onDesktopRightClick}>
                          {t("stage.desktopRightClick")}
                        </button>
                      )}
                      {onToggleRelativeMouse && (
                        <button
                          className={`kr-btn ${relativeMouseLocked ? "active" : ""}`}
                          onClick={onToggleRelativeMouse}
                        >
                          {relativeMouseLocked
                            ? t("stage.relativeMouseLocked")
                            : t("stage.relativeMouseBtn")}
                        </button>
                      )}
                      {onToggleSmartMacWinMap && (
                        <button
                          type="button"
                          className={`kr-btn ${smartMacWinMap ? "active" : ""}`}
                          onClick={onToggleSmartMacWinMap}
                        >
                          {t("stage.smartKeymapBtn")}
                        </button>
                      )}
                    </>
                  ) : (
                    <>
                      <button className="kr-btn" onClick={() => onSendNav("back")}>
                        {t("stage.navBack")}
                      </button>
                      <button className="kr-btn" onClick={() => onSendNav("home")}>
                        {t("stage.navHome")}
                      </button>
                      <button className="kr-btn" onClick={() => onSendNav("recents")}>
                        {t("stage.navRecents")}
                      </button>
                      <button className="kr-btn" onClick={() => onSendNav("vol_up")}>
                        {t("stage.navVolUp")}
                      </button>
                      <button className="kr-btn" onClick={() => onSendNav("vol_down")}>
                        {t("stage.navVolDown")}
                      </button>
                      <button className="kr-btn" onClick={() => onSendNav("rotate")}>
                        {t("stage.navRotate")}
                      </button>
                    </>
                  )}
                  {onToggleAutoClipboard && (
                    <button
                      className={`kr-btn ${autoClipboard ? "active" : ""}`}
                      onClick={onToggleAutoClipboard}
                    >
                      {t("stage.autoClipBtn")}
                    </button>
                  )}
                  <div style={{ display: "flex", alignItems: "center", gap: 4, flex: "1 1 180px", maxWidth: 300 }}>
                    <input
                      className="kr-input"
                      style={{ width: "100%", minWidth: 0, height: 32 }}
                      value={quickTextInput}
                      onChange={(e) => setQuickTextInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && quickTextInput) onSendText();
                      }}
                      placeholder={t("stage.textInputPlaceholder")}
                    />
                    <button className="kr-btn primary" disabled={!quickTextInput} onClick={onSendText}>
                      {t("stage.sendTextBtn")}
                    </button>
                    <button className="kr-btn" onClick={onPushClipboard}>
                      {t("stage.pushClipBtn")}
                    </button>
                    <button className="kr-btn" onClick={onPullClipboard}>
                      {t("stage.pullClipBtn")}
                    </button>
                    {isDesktopTarget && (
                      <button
                        type="button"
                        className="kr-btn"
                        title={t("stage.toolbarCollapse")}
                        onClick={() => {
                          setKeybarOpen(false);
                          setToolbarCollapsed(true);
                        }}
                      >
                        ▾
                      </button>
                    )}
                  </div>
                </div>
              )}
            </>
          );
        })()
      ) : (
        <div
          style={{
            flex: 1,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            padding: 28,
            gap: 14,
            textAlign: "center",
          }}
        >
          <KukuLogo size={54} />
          <div style={{ fontSize: 16, fontWeight: 700, color: "var(--text-strong)" }}>
            {t("stage.emptyTitle")}
          </div>
          <div style={{ fontSize: 12.5, color: "var(--text-secondary)", maxWidth: 420, lineHeight: 1.6 }}>
            {t("stage.emptyDesc")}
          </div>
          <button
            type="button"
            className="kr-btn primary"
            onClick={onBackToDevices}
          >
            {t("stage.openManagerBtn")}
          </button>
        </div>
      )}
    </main>
  );
}
