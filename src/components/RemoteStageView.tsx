import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MutableRefObject,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { capturePointerSafe, isIosClient, remoteApi } from "../api/remote";
import type {
  AccountSessionView,
  BuiltinKeymapSummary,
  ConnectedHostView,
  KeymapProfile,
  PipelineDiagnostics,
  RemoteHostUpdateStatus,
  RemoteTargetSummary,
  StreamQualityPreset,
} from "../types/remote";
import {
  clampViewport,
  computeLayoutBoxZoomStyle,
  DEFAULT_VIEWPORT,
  isMobileCrispPixelated,
  panViewportToRevealPoint,
  type DesktopTouchMode,
  type ViewportTransform,
} from "../utils/kukuDesktopInput";
import {
  loadStageShortcutPreferences,
  STAGE_PREFS_SYNC_EVENT,
  type StageShortcutPreferences,
} from "../utils/stageViewportPreferences";
import {
  clampStagePanOffset,
  computeStageViewportMetrics,
  DEFAULT_STAGE_VIEWPORT_STATE,
  type EdgePushGlowState,
  type StagePanOffset,
  type StageScaleMode,
  type StageViewportMetrics,
  type StageViewportState,
} from "../utils/stageViewportEngine";
import { KukuLogo, OfflineScreenArt } from "./Icons";
import { localizeRemoteError } from "../utils/errorLocalizer";
import {
  formatCleanPeerAddr,
  formatStageConnectionMode,
  isHostDirectWanP2p,
  isHostOnLan,
  resolveStageTransportBadge,
} from "../utils/lanTransport";
import { DesktopStageBar } from "./DesktopStageBar";
import { StageMinimap } from "./StageMinimap";
import { MobileKeyboardDock } from "./MobileKeyboardDock";
import { MobileControlCenter } from "./MobileControlCenter";
import { LandscapeEdgeTriggers, MobileGestureGuide } from "./MobileGestureGuide";
import { TouchVirtualMouseOverlay } from "./TouchVirtualMouseOverlay";
import { DisplayResolutionScopeModal } from "./DisplayResolutionScopeModal";
import {
  clearSavedDisplayResolutionPolicy,
  commitDisplayResolutionPolicyChoice,
  didHostAckPermanentResolution,
  loadAllDisplayResolutionPolicies,
  shouldAutoApplyPolicyOnConnect,
  subscribeDisplayResolutionPolicyChanges,
  type DisplayResolutionRequestSpec,
  type DisplayResolutionScope,
  type SavedDisplayResolutionPolicy,
} from "../utils/displayResolutionPolicy";
import {
  loadTouchVirtualMouseEnabled,
  resetZoom1EdgePan,
  saveTouchVirtualMouseEnabled,
} from "../utils/touchVirtualMouseEngine";

interface RemoteStageViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  isMobile?: boolean;
  account: AccountSessionView | null;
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
  canvasKey?: number;
  stageBoxRef?: RefObject<HTMLDivElement | null>;
  stageWrapRef?: RefObject<HTMLDivElement | null>;
  stageTransformDomRef?: RefObject<HTMLDivElement | null>;
  onCanvasPointer: (
    phase: "down" | "move" | "up",
    e: ReactPointerEvent<HTMLElement>
  ) => void;
  onCanvasWheel?: (e: React.WheelEvent<HTMLElement>) => void;
  onDesktopRightClick?: () => void;
  onFloatingMouseButton?: (buttonMask: number, pressed: boolean) => void;
  onFloatingWheelDelta?: (dy: number, dx?: number) => void;
  onVirtualMousePointer?: (buttonsMask: number, normX: number, normY: number) => void;
  onApplyMobileViewportPan?: (nextVp: ViewportTransform, commitState?: boolean) => void;
  lastDesktopFocusNormRef?: RefObject<{ x: number; y: number }>;
  onMobileObstacleMetricsChange?: (metrics: {
    bottomObstaclePx: number;
    rightObstaclePx: number;
    effWrapW: number;
    effWrapH: number;
    effBoxW: number;
    effBoxH: number;
  }) => void;
  qualityPreset?: StreamQualityPreset;
  onChangeQualityPreset?: (preset: StreamQualityPreset) => void;
  targetFps?: number;
  fpsAuto?: boolean;
  onChangeTargetFps?: (fps: number | null) => void;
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
  viewportLiveRef?: RefObject<ViewportTransform>;
  onResetViewport?: () => void;
  virtualCursor?: { x: number; y: number; visible: boolean; dragging: boolean };
  virtualCursorLiveRef?: RefObject<{ x: number; y: number; visible: boolean; dragging: boolean }>;
  virtualCursorDomRef?: RefObject<HTMLDivElement | null>;
  pointerSpeed?: number;
  onChangePointerSpeed?: (speed: number) => void;
  autoHideCursor?: boolean;
  onToggleAutoHideCursor?: () => void;
  viewOnlyMode?: boolean;
  onToggleViewOnlyMode?: () => void;
  cssRotated90?: boolean | 0 | 90 | -90;
  onToggleRotateScreen?: () => void;
  rightClickModeHeld?: boolean;
  onRightClickModeHold?: (held: boolean) => void;
  onModifierHold?: (bit: number, held: boolean) => void;
  remoteAudioEnabled?: boolean;
  onToggleRemoteAudio?: () => void;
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
  captureSystemShortcuts?: boolean;
  onToggleCaptureSystemShortcuts?: () => void;
  trackpadGesturePassthrough?: boolean;
  onToggleTrackpadGesturePassthrough?: () => void;
  stickyModifiers?: number;
  onToggleStickyModifier?: (bit: number) => void;
  onSetStickyModifiers?: (mask: number) => void;
  onTapVirtualHidKey?: (usage: number, modifiersOverride?: number) => void;
  onDirectText?: (text: string) => void;
  onSelectTarget: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onRefreshHosts?: () => Promise<void> | void;
  onShowToast?: (msg: string) => void;
  onStartTarget: (hostId: string, targetId: string) => void;
  onStopTarget?: (hostId: string, targetId: string) => void;
  onReconnect: () => void;
  streamReconnectNonce?: number;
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
  pendingConnect?: {
    label: string;
    subtitle?: string;
    hostId?: string;
  } | null;
  onCancelPendingConnect?: () => void;
  stageViewportState?: StageViewportState;
  stageMetricsRef?: MutableRefObject<StageViewportMetrics | null>;
  minimapCanvasRef?: RefObject<HTMLCanvasElement | null>;
  onChangeStageScaleMode?: (mode: StageScaleMode) => void;
  onChangeCustomPhysicalScale?: (scale: number) => void;
  onChangeStagePanOffset?: (nextPan: StagePanOffset) => void;
  onPixelatedChange?: (isPixelated: boolean) => void;
  onMinimapVisibilityChange?: (visible: boolean) => void;
  onStageStreamHintChange?: (hint: {
    forceNative1To1: boolean;
    minAutoShortPx: number;
  }) => void;
  handToolActive?: boolean;
  spacePanHeld?: boolean;
  onToggleHandTool?: () => void;
  minimapEnabled?: boolean;
  onToggleMinimap?: () => void;
  edgePushGlow?: EdgePushGlowState;
  stageHudToast?: string | null;
  toolbarForceRevealed?: boolean;
  forceExitFullscreenNonce?: number;
  handoffHold?: { newVersion: string; reconnected: boolean } | null;
  hostUiHotPill?: { hostId: string; version: string; done: boolean } | null;
  remoteHostUpdateStatus?: RemoteHostUpdateStatus | null;
  onUpdateRemoteHostUpdateStatus?: (status: RemoteHostUpdateStatus) => void;
  hostCursorHidden?: boolean;
  onToggleHostCursorHidden?: () => void;
  onTrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  onUntrackVirtualDisplay?: (hostId: string, targetId: string) => void;
  stageDragOver?: boolean;
  onStageHtml5Drop?: (files: File[]) => void;
  onStageDragOverChange?: (over: boolean) => void;
  stageTransferProgress?: {
    active: boolean;
    direction?: "upload" | "download";
    doneCount: number;
    totalCount: number;
    transferredBytes: number;
    totalBytes: number;
    activeFileName: string;
    stagedLocalPaths?: string[];
    error?: string | null;
  } | null;
  onDismissTransferProgress?: () => void;
  activeRemoteFileDrag?: {
    files: Array<{ name: string; remotePath: string; sizeBytes: number; isDir: boolean }>;
    hovered: boolean;
  } | null;
  onRemoteDragDockHoverChange?: (hovered: boolean) => void;
  onDropRemoteFilesToLocal?: () => void;
  onStartNativeFileDrag?: (paths: string[]) => void;
  onRevealLocalPath?: (path: string) => void;
  pendingApkDropPrompt?: {
    files: Array<{ localPath: string; fileName: string; sizeBytes: number }>;
    isWebFiles?: File[];
  } | null;
  onResolveApkDropPrompt?: (action: "install" | "share" | "cancel") => void;
  pendingRemoteClipboardBanner?: {
    files: Array<{ name: string; remotePath: string; sizeBytes: number; isDir: boolean }>;
    totalBytes: number;
    targetId?: string;
  } | null;
  onConfirmSyncRemoteClipboard?: () => void;
  onDismissRemoteClipboardBanner?: () => void;
  onPasteLocalBundleToRemote?: () => void;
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
    left: { xPct: 64, yPct: 76 },
    right: { xPct: 74, yPct: 76 },
  },
};

function loadSavedMouseBtnLayout(): SavedMouseBtnLayout {
  if (typeof window === "undefined") return DEFAULT_MOUSE_BTN_LAYOUT;
  try {
    const raw = window.localStorage.getItem(MOUSE_BTN_POS_KEY);
    if (!raw) return DEFAULT_MOUSE_BTN_LAYOUT;
    const p = JSON.parse(raw) as Partial<SavedMouseBtnLayout>;
    const clampPt = (
      pt: Partial<MouseBtnCoord> | undefined,
      fb: MouseBtnCoord,
      maxX = 92,
      maxY = 86
    ): MouseBtnCoord => ({
      xPct: typeof pt?.xPct === "number" ? Math.min(maxX, Math.max(8, pt.xPct)) : fb.xPct,
      yPct: typeof pt?.yPct === "number" ? Math.min(maxY, Math.max(10, pt.yPct)) : fb.yPct,
    });
    return {
      portrait: {
        left: clampPt(p.portrait?.left, DEFAULT_MOUSE_BTN_LAYOUT.portrait.left, 92, 86),
        right: clampPt(p.portrait?.right, DEFAULT_MOUSE_BTN_LAYOUT.portrait.right, 92, 86),
      },
      landscape: {
        left: clampPt(p.landscape?.left, DEFAULT_MOUSE_BTN_LAYOUT.landscape.left, 78, 84),
        right: clampPt(p.landscape?.right, DEFAULT_MOUSE_BTN_LAYOUT.landscape.right, 78, 84),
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
  const dropFilter = "drop-shadow(0 1px 1.8px rgba(0,0,0,0.92))";
  if (cssCursor === "text") {
    return (
      <svg
        width="13"
        height="16"
        viewBox="0 0 20 24"
        style={{ transform: "translate(-6.5px, -8px)", filter: dropFilter }}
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
        style={{ transform: "translate(-4px, -1.5px)", filter: dropFilter }}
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
  if (cssCursor === "ew-resize" || cssCursor === "col-resize") {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-8px, -8px)", filter: dropFilter }}
      >
        <path
          d="M2 12 L7 7 V10.5 H17 V7 L22 12 L17 17 V13.5 H7 V17 Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (cssCursor === "ns-resize" || cssCursor === "row-resize") {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-8px, -8px)", filter: dropFilter }}
      >
        <path
          d="M12 2 L17 7 H13.5 V17 H17 L12 22 L7 17 H10.5 V7 H7 Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (cssCursor === "nwse-resize" || cssCursor === "nesw-resize") {
    const rot = cssCursor === "nwse-resize" ? 45 : -45;
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        style={{
          transform: `translate(-8px, -8px) rotate(${rot}deg)`,
          filter: dropFilter,
        }}
      >
        <path
          d="M2 12 L7 7 V10.5 H17 V7 L22 12 L17 17 V13.5 H7 V17 Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (cssCursor === "grab" || cssCursor === "grabbing" || cssCursor === "move") {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-8px, -8px)", filter: dropFilter }}
      >
        <path
          d="M12 2 L15.5 5.5 H13.2 V10.8 H18.5 V8.5 L22 12 L18.5 15.5 V13.2 H13.2 V18.5 H15.5 L12 22 L8.5 18.5 H10.8 V13.2 H5.5 V15.5 L2 12 L5.5 8.5 V10.8 H10.8 V5.5 H8.5 Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.4"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  if (cssCursor === "crosshair") {
    return (
      <svg
        width="16"
        height="16"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-8px, -8px)", filter: dropFilter }}
      >
        <path
          d="M12 3 V21 M3 12 H21"
          stroke="#ffffff"
          strokeWidth="2.6"
          strokeLinecap="round"
        />
        <path
          d="M12 3 V21 M3 12 H21"
          stroke="#111827"
          strokeWidth="1.1"
          strokeLinecap="round"
        />
      </svg>
    );
  }
  if (cssCursor === "not-allowed") {
    return (
      <svg
        width="15"
        height="15"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-7.5px, -7.5px)", filter: dropFilter }}
      >
        <circle cx="12" cy="12" r="8.5" fill="rgba(17,24,39,0.55)" stroke="#ef4444" strokeWidth="2.4" />
        <path d="M6.3 6.3 L17.7 17.7" stroke="#ef4444" strokeWidth="2.4" strokeLinecap="round" />
      </svg>
    );
  }
  if (cssCursor === "wait" || cssCursor === "progress") {
    return (
      <svg
        width="15"
        height="15"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-7.5px, -7.5px)", filter: dropFilter }}
      >
        <circle cx="12" cy="12" r="8.5" fill="rgba(17,24,39,0.62)" stroke="#ffffff" strokeWidth="2" />
        <path d="M12 7 V12 L15.5 14" stroke="#60a5fa" strokeWidth="2.2" strokeLinecap="round" />
      </svg>
    );
  }
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      style={{ transform: "translate(-1.5px, -1px)", filter: dropFilter }}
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
    isMobile = false,
    account,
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
    canvasKey = 0,
    stageBoxRef,
    stageWrapRef,
    stageTransformDomRef,
    onCanvasPointer,
    onCanvasWheel,
    onFloatingMouseButton,
    onFloatingWheelDelta,
    onVirtualMousePointer,
    onApplyMobileViewportPan,
    lastDesktopFocusNormRef,
    onMobileObstacleMetricsChange,
    qualityPreset = "auto",
    onChangeQualityPreset,
    targetFps = 60,
    fpsAuto = true,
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
    viewportLiveRef,
    onResetViewport,
    virtualCursor,
    virtualCursorLiveRef,
    virtualCursorDomRef,
    pointerSpeed = 1.0,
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
    remoteAudioEnabled = true,
    onToggleRemoteAudio,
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
    captureSystemShortcuts = true,
    onToggleCaptureSystemShortcuts,
    trackpadGesturePassthrough = true,
    onToggleTrackpadGesturePassthrough,
    stickyModifiers = 0,
    onToggleStickyModifier,
    onSetStickyModifiers,
    onTapVirtualHidKey,
    onDirectText,
    onSelectTarget,
    onStartTarget,
    onStopTarget,
    onReconnect,
    streamReconnectNonce = 0,
    reconnectStatus = null,
    onRetryReconnectNow,
    onSendNav,
    onSendText,
    onPushClipboard,
    onPullClipboard,
    onBackToDevices,
    stageBackHandlerRef,
    onRefreshHosts,
    onShowToast,
    pendingConnect = null,
    onCancelPendingConnect,
    stageViewportState = DEFAULT_STAGE_VIEWPORT_STATE,
    stageMetricsRef,
    minimapCanvasRef,
    onChangeStageScaleMode,
    onChangeCustomPhysicalScale,
    onChangeStagePanOffset,
    onPixelatedChange,
    onMinimapVisibilityChange,
    onStageStreamHintChange,
    handToolActive = false,
    spacePanHeld = false,
    onToggleHandTool,
    minimapEnabled = true,
    onToggleMinimap,
    edgePushGlow = { left: 0, right: 0, top: 0, bottom: 0 },
    stageHudToast = null,
    toolbarForceRevealed = false,
    forceExitFullscreenNonce = 0,
    handoffHold = null,
    hostUiHotPill = null,
    remoteHostUpdateStatus = null,
    onUpdateRemoteHostUpdateStatus,
    hostCursorHidden = false,
    onToggleHostCursorHidden,
    onTrackVirtualDisplay,
    onUntrackVirtualDisplay,
    stageDragOver = false,
    onStageHtml5Drop,
    onStageDragOverChange,
    stageTransferProgress = null,
    onDismissTransferProgress,
    activeRemoteFileDrag = null,
    onRemoteDragDockHoverChange,
    onDropRemoteFilesToLocal,
    onStartNativeFileDrag,
    onRevealLocalPath,
    pendingApkDropPrompt = null,
    onResolveApkDropPrompt,
    pendingRemoteClipboardBanner = null,
    onConfirmSyncRemoteClipboard,
    onDismissRemoteClipboardBanner,
    onPasteLocalBundleToRemote,
  } = props;

  const html5DragDepthRef = useRef(0);

  const [isFullscreen, setIsFullscreen] = useState(false);
  const [liveDpr, setLiveDpr] = useState<number>(() =>
    typeof window !== "undefined" ? Math.max(0.5, window.devicePixelRatio || 1) : 1
  );
  const [displayFrameSize, setDisplayFrameSize] = useState<{ width: number; height: number }>({
    width: 0,
    height: 0,
  });
  const [handDragging, setHandDragging] = useState(false);
  const handDragRef = useRef<{
    active: boolean;
    pointerId: number;
    startClientX: number;
    startClientY: number;
    startPanX: number;
    startPanY: number;
  }>({
    active: false,
    pointerId: -1,
    startClientX: 0,
    startClientY: 0,
    startPanX: 0,
    startPanY: 0,
  });

  useEffect(() => {
    if (typeof window === "undefined") return;
    let cancelled = false;
    const syncFs = () => {
      void remoteApi.getWindowFullscreen().then((fs) => {
        if (!cancelled) setIsFullscreen(fs);
      });
    };
    syncFs();
    const onDomFs = () => syncFs();
    document.addEventListener("fullscreenchange", onDomFs);
    window.addEventListener("resize", syncFs, { passive: true });
    return () => {
      cancelled = true;
      document.removeEventListener("fullscreenchange", onDomFs);
      window.removeEventListener("resize", syncFs);
    };
  }, []);

  useEffect(() => {
    if (forceExitFullscreenNonce <= 0) return;
    void remoteApi.setWindowFullscreen(false).then(setIsFullscreen);
  }, [forceExitFullscreenNonce]);

  // Live `devicePixelRatio` tracking across monitor drags / OS DPI scaling changes
  useEffect(() => {
    if (typeof window === "undefined") return;
    let mql: MediaQueryList | null = null;
    const updateDpr = () => {
      const next = Math.max(0.5, window.devicePixelRatio || 1);
      setLiveDpr((prev) => (Math.abs(prev - next) < 0.001 ? prev : next));
    };
    const bindDprMedia = () => {
      mql?.removeEventListener?.("change", onMqlChange);
      if (typeof window.matchMedia === "function") {
        mql = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
        mql.addEventListener?.("change", onMqlChange);
      }
    };
    const onMqlChange = () => {
      updateDpr();
      bindDprMedia();
    };
    updateDpr();
    bindDprMedia();
    window.addEventListener("resize", updateDpr, { passive: true });
    return () => {
      mql?.removeEventListener?.("change", onMqlChange);
      window.removeEventListener("resize", updateDpr);
    };
  }, []);

  // Mobile KuKu states
  const [mobileKeyboardOpen, setMobileKeyboardOpen] = useState(false);
  const [keyboardObstaclePx, setKeyboardObstaclePx] = useState(0);
  const [unoccludedFrameSize, setUnoccludedFrameSize] = useState<{ width: number; height: number }>({
    width: 0,
    height: 0,
  });
  const [stagePrefs, setStagePrefs] = useState<StageShortcutPreferences>(() =>
    loadStageShortcutPreferences()
  );
  const wasMobileKeyboardOccludingRef = useRef(false);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const onSync = (ev: Event) => {
      const detail = (ev as CustomEvent<StageShortcutPreferences>).detail;
      setStagePrefs(detail ?? loadStageShortcutPreferences());
    };
    window.addEventListener(STAGE_PREFS_SYNC_EVENT, onSync);
    return () => window.removeEventListener(STAGE_PREFS_SYNC_EVENT, onSync);
  }, []);

  // Measure `displayFrameSize` of `stageWrapRef` inner content-box across both desktop & mobile
  // so WebKit (including iOS 14–15 without CSS container queries) always computes exact
  // aspect-locked pixel dimensions without `<canvas>` blowing up to intrinsic backing size.
  useLayoutEffect(() => {
    if (typeof window === "undefined") return;
    const el = stageWrapRef?.current;
    if (!el) return;
    const measure = () => {
      const cs = window.getComputedStyle(el);
      const padL = parseFloat(cs.paddingLeft || "0") || 0;
      const padR = parseFloat(cs.paddingRight || "0") || 0;
      const padT = parseFloat(cs.paddingTop || "0") || 0;
      const padB = parseFloat(cs.paddingBottom || "0") || 0;
      const w = Math.max(0, Math.floor(el.clientWidth - padL - padR));
      const h = Math.max(0, Math.floor(el.clientHeight - padT - padB));
      if (w > 0 && h > 0) {
        setDisplayFrameSize((prev) =>
          prev.width === w && prev.height === h ? prev : { width: w, height: h }
        );
        if (!mobileKeyboardOpen && !softKeyboardVisible && keyboardInsetPx <= 0 && keyboardObstaclePx <= 0) {
          setUnoccludedFrameSize((prev) =>
            prev.width === w && prev.height === h ? prev : { width: w, height: h }
          );
        }
      }
    };
    measure();
    let ro: ResizeObserver | null = null;
    let measureRaf = 0;
    if (typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(() => {
        if (measureRaf) return;
        measureRaf = window.requestAnimationFrame(() => {
          measureRaf = 0;
          measure();
        });
      });
      ro.observe(el);
    }
    const onOrientChange = () => {
      measure();
      window.requestAnimationFrame(measure);
    };
    window.addEventListener("resize", measure, { passive: true });
    window.addEventListener("orientationchange", onOrientChange);
    window.screen?.orientation?.addEventListener?.("change", onOrientChange);
    window.visualViewport?.addEventListener("resize", measure, { passive: true });
    return () => {
      if (measureRaf) window.cancelAnimationFrame(measureRaf);
      ro?.disconnect();
      window.removeEventListener("resize", measure);
      window.removeEventListener("orientationchange", onOrientChange);
      window.screen?.orientation?.removeEventListener?.("change", onOrientChange);
      window.visualViewport?.removeEventListener("resize", measure);
    };
  }, [
    isMobile,
    stageWrapRef,
    activeHost?.host_id,
    activeTarget?.id,
    isFullscreen,
    cssRotated90,
    keyboardInsetPx,
    softKeyboardVisible,
    mobileKeyboardOpen,
    keyboardObstaclePx,
  ]);
  const [mobileActionsOpen, setMobileActionsOpen] = useState(false);
  const [floatingMouseVisible, setFloatingMouseVisible] = useState(true);
  const [touchVirtualMouseEnabled, setTouchVirtualMouseEnabled] = useState<boolean>(() =>
    loadTouchVirtualMouseEnabled()
  );
  const touchVmouseBackRef = useRef<(() => boolean) | null>(null);
  const localViewportFallbackRef = useRef<ViewportTransform>(viewport);
  localViewportFallbackRef.current = viewport;
  const [micEnabled, setMicEnabled] = useState(false);
  const [showMicInQuickBar, setShowMicInQuickBar] = useState(false);
  const [autoHideToolbar, setAutoHideToolbar] = useState(false);
  const [toolbarAutoHidden, setToolbarAutoHidden] = useState(false);
  const [railCollapsed, setRailCollapsed] = useState(false);
  const [edgeShortcutsVisible, setEdgeShortcutsVisible] = useState(true);
  const [gestureGuideOpen, setGestureGuideOpen] = useState(false);
  const [signalPopupOpen, setSignalPopupOpen] = useState(false);
  const [lagPopupOpen, setLagPopupOpen] = useState(false);
  const [fitWindowMap, setFitWindowMap] = useState<Record<string, boolean>>({});
  const [fitWindowPermanentMap, setFitWindowPermanentMap] = useState<Record<string, boolean>>({});
  const [sessionPinnedResShortMap, setSessionPinnedResShortMap] = useState<Record<string, number>>({});
  const [savedResPolicies, setSavedResPolicies] = useState<
    Record<string, SavedDisplayResolutionPolicy>
  >(() => loadAllDisplayResolutionPolicies());
  const [pendingResScopeSpec, setPendingResScopeSpec] =
    useState<DisplayResolutionRequestSpec | null>(null);
  const [applyingResScope, setApplyingResScope] = useState(false);
  const [displayModesRefreshNonce, setDisplayModesRefreshNonce] = useState(0);
  const appliedConnEpochRef = useRef<string>("");
  const lastFitReqRef = useRef<{ key: string; w: number; h: number }>({ key: "", w: 0, h: 0 });
  const [oneToOneFullscreenActive, setOneToOneFullscreenActive] = useState(false);
  const [mobileNative1To1Forced, setMobileNative1To1Forced] = useState(false);
  const wasFullscreenRef = useRef(false);
  const autoFitFrom1To1FullscreenRef = useRef<{
    sessionKey: string;
    hostId: string;
    targetId: string;
  } | null>(null);
  const autoScaleFrom1To1FullscreenRef = useRef<StageScaleMode | null>(null);
  const [showHudStats, setShowHudStats] = useState<boolean>(() => {
    if (typeof window === "undefined") return true;
    try {
      const saved = window.localStorage.getItem(SHOW_HUD_STATS_KEY);
      return saved === null ? true : saved === "1";
    } catch {
      return true;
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
    const onPip = (ev: Event) => {
      const active = Boolean((ev as CustomEvent<{ active?: boolean }>).detail?.active);
      if (active) {
        setMobileActionsOpen(false);
        setMobileKeyboardOpen(false);
        setSignalPopupOpen(false);
        setLagPopupOpen(false);
      }
    };
    window.addEventListener("kuku-system-pip", onPip);
    return () => window.removeEventListener("kuku-system-pip", onPip);
  }, []);

  useEffect(() => {
    return subscribeDisplayResolutionPolicyChanges(() => {
      setSavedResPolicies(loadAllDisplayResolutionPolicies());
    });
  }, []);

  useEffect(() => {
    if (!stageBackHandlerRef) return;
    stageBackHandlerRef.current = () => {
      if (pendingResScopeSpec) {
        if (!applyingResScope) {
          setPendingResScopeSpec(null);
        }
        return true;
      }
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
      if (touchVmouseBackRef.current?.()) {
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
    pendingResScopeSpec,
    applyingResScope,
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
    let settleRaf = 0;
    const syncNativeOrient = () => {
      setIsNativeLandscape(window.innerWidth > window.innerHeight);
    };
    const onOrientChange = () => {
      syncNativeOrient();
      if (settleRaf) window.cancelAnimationFrame(settleRaf);
      settleRaf = window.requestAnimationFrame(() => {
        settleRaf = 0;
        syncNativeOrient();
      });
    };
    window.addEventListener("resize", syncNativeOrient, { passive: true });
    window.addEventListener("orientationchange", onOrientChange);
    window.screen?.orientation?.addEventListener?.("change", onOrientChange);
    return () => {
      if (settleRaf) window.cancelAnimationFrame(settleRaf);
      window.removeEventListener("resize", syncNativeOrient);
      window.removeEventListener("orientationchange", onOrientChange);
      window.screen?.orientation?.removeEventListener?.("change", onOrientChange);
    };
  }, []);

  const cssRotDeg: 0 | 90 | -90 =
    cssRotated90 === -90 ? -90 : cssRotated90 === 90 || cssRotated90 === true ? 90 : 0;
  const isCssRotated = cssRotDeg !== 0;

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
  const isLandscapeStage = isNativeLandscape || isCssRotated;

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

  const activeDesktopTargetKey =
    isDesktopTarget && activeHost && activeTarget
      ? `${activeHost.host_id}::${activeTarget.id}`
      : "";
  const activeDesktopSessionKey = !isMobile ? activeDesktopTargetKey : "";
  const [hiDpiOverrideMap, setHiDpiOverrideMap] = useState<Record<string, boolean>>({});
  const autoHiDpiProbedRef = useRef<Set<string>>(new Set());
  const activeHiDpiOverride = activeDesktopTargetKey
    ? hiDpiOverrideMap[activeDesktopTargetKey]
    : undefined;
  const handleChangeHiDpiOverride = (enabled: boolean) => {
    if (!activeDesktopTargetKey) return;
    setHiDpiOverrideMap((prev) => ({ ...prev, [activeDesktopTargetKey]: enabled }));
  };

  const activeSavedResPolicy: SavedDisplayResolutionPolicy | null = activeDesktopTargetKey
    ? savedResPolicies[activeDesktopTargetKey] ?? null
    : null;

  // Clear session-only temporary resolution / fit-window overrides on disconnect so temporary
  // adjustments never leak into subsequent connections ("临时调整仅本次生效，下次连接不影响").
  useEffect(() => {
    if (!activeHost?.connected) {
      appliedConnEpochRef.current = "";
      if (activeDesktopTargetKey) {
        autoHiDpiProbedRef.current.delete(activeDesktopTargetKey);
        setFitWindowMap((prev) =>
          prev[activeDesktopTargetKey] ? { ...prev, [activeDesktopTargetKey]: false } : prev
        );
        setFitWindowPermanentMap((prev) =>
          prev[activeDesktopTargetKey] ? { ...prev, [activeDesktopTargetKey]: false } : prev
        );
        setSessionPinnedResShortMap((prev) =>
          prev[activeDesktopTargetKey] ? { ...prev, [activeDesktopTargetKey]: 0 } : prev
        );
      } else {
        autoHiDpiProbedRef.current.clear();
        setFitWindowMap({});
        setFitWindowPermanentMap({});
        setSessionPinnedResShortMap({});
      }
    }
  }, [activeHost?.connected, activeDesktopTargetKey]);

  // Automatic resolution policy application on every connect / reconnect:
  // - `on_connect`: Automatically switches the controlled display to the saved resolution (or `fit_window` / `match_mobile`).
  // - `permanent`: Protects HiDPI & stream resolution ceiling (and re-applies on legacy un-upgraded hosts).
  useEffect(() => {
    if (
      !activeDesktopTargetKey ||
      !activeHost?.connected ||
      !activeTarget ||
      !isTargetRunning ||
      reconnectStatus?.active ||
      handoffHold
    ) {
      return;
    }
    const epochKey = `${activeDesktopTargetKey}::${streamReconnectNonce}`;
    if (appliedConnEpochRef.current === epochKey) {
      return;
    }
    appliedConnEpochRef.current = epochKey;

    const policy = savedResPolicies[activeDesktopTargetKey] ?? null;
    if (!policy) {
      return;
    }
    if (typeof policy.hiDpi === "boolean") {
      setHiDpiOverrideMap((prev) => ({ ...prev, [activeDesktopTargetKey]: policy.hiDpi! }));
    }
    if (policy.hiDpi === false || shouldAutoApplyPolicyOnConnect(policy)) {
      autoHiDpiProbedRef.current.add(activeDesktopTargetKey);
    }

    if (policy.kind !== "fit_window" && policy.width > 0 && policy.height > 0) {
      const backingFactor = isMacTarget && policy.hiDpi ? 2 : 1;
      const minShort = Math.min(
        2160,
        Math.min(policy.width, policy.height) * backingFactor
      );
      setSessionPinnedResShortMap((prev) => ({ ...prev, [activeDesktopTargetKey]: minShort }));
    }

    if (!shouldAutoApplyPolicyOnConnect(policy)) {
      return;
    }

    const hostId = activeHost.host_id;
    const targetId = activeTarget.id;

    if (policy.kind === "fit_window") {
      if (!isMobile && activeDesktopSessionKey) {
        setFitWindowPermanentMap((prev) => ({ ...prev, [activeDesktopSessionKey]: false }));
        setFitWindowMap((prev) => ({ ...prev, [activeDesktopSessionKey]: true }));
        lastFitReqRef.current = { key: "", w: 0, h: 0 };
        if (stageViewportState.scaleMode !== "adaptive") {
          onChangeStageScaleMode?.("adaptive");
        }
      }
      return;
    }

    if (activeDesktopSessionKey) {
      setFitWindowMap((prev) =>
        prev[activeDesktopSessionKey] ? { ...prev, [activeDesktopSessionKey]: false } : prev
      );
      setFitWindowPermanentMap((prev) =>
        prev[activeDesktopSessionKey] ? { ...prev, [activeDesktopSessionKey]: false } : prev
      );
    }

    let cancelled = false;
    const isPermWire = policy.scope === "permanent";
    void remoteApi
      .setRemoteDisplayResolution(
        hostId,
        targetId,
        policy.width,
        policy.height,
        policy.hiDpi,
        isPermWire
      )
      .then((detail) =>
        remoteApi
          .listRemoteDisplayModes(hostId, targetId)
          .catch(() => null)
          .then((fresh) => ({ detail, fresh }))
      )
      .then(({ detail, fresh }) => {
        if (cancelled) return;
        if (
          isPermWire &&
          policy.legacyHostFallback &&
          didHostAckPermanentResolution(detail, fresh?.original ?? null, fresh?.current ?? null)
        ) {
          commitDisplayResolutionPolicyChoice({
            hostId,
            targetId,
            scope: "permanent",
            spec: {
              kind: policy.kind,
              width: policy.width,
              height: policy.height,
              hiDpi: policy.hiDpi,
            },
            hostAckPermanent: true,
          });
        }
        setDisplayModesRefreshNonce((n) => n + 1);
        void remoteApi.refreshHostTargets(hostId).catch(() => {});
        void remoteApi.requestRemoteKeyframe(hostId).catch(() => {});
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [
    activeDesktopTargetKey,
    activeDesktopSessionKey,
    activeHost?.host_id,
    activeHost?.connected,
    activeTarget?.id,
    isTargetRunning,
    isMacTarget,
    isMobile,
    reconnectStatus?.active,
    handoffHold,
    streamReconnectNonce,
    savedResPolicies,
    stageViewportState.scaleMode,
    onChangeStageScaleMode,
  ]);

  // RustDesk-style automatic Retina HiDPI upgrade on connect:
  // When connecting to a macOS display (or any virtual display) currently operating in `1x` Low-DPI
  // where a matching `2x` Retina HiDPI mode exists at the exact same logical workspace resolution,
  // engage `2x` Retina HiDPI automatically without disturbing window layout (restored on disconnect).
  useEffect(() => {
    if (
      !activeDesktopTargetKey ||
      !activeHost?.connected ||
      !activeTarget ||
      !isTargetRunning ||
      activeHiDpiOverride === false ||
      shouldAutoApplyPolicyOnConnect(activeSavedResPolicy) ||
      activeSavedResPolicy?.hiDpi === false
    ) {
      return;
    }
    const isVirtualTarget = Boolean(activeTarget.capabilities.desktop?.is_virtual);
    if (!isMacTarget && !isVirtualTarget) {
      return;
    }
    if (autoHiDpiProbedRef.current.has(activeDesktopTargetKey)) {
      return;
    }
    autoHiDpiProbedRef.current.add(activeDesktopTargetKey);
    const hostId = activeHost.host_id;
    const targetId = activeTarget.id;
    let cancelled = false;
    void remoteApi
      .listRemoteDisplayModes(hostId, targetId)
      .then((info) => {
        if (cancelled) return;
        if (info.current_hi_dpi || info.supports_hi_dpi === false) {
          return;
        }
        const [cw, ch] = info.current;
        const sameResHasHiDpi = info.modes.some(
          (m) => m.width === cw && m.height === ch && m.has_hi_dpi
        );
        if (sameResHasHiDpi || isVirtualTarget) {
          return remoteApi
            .setRemoteDisplayResolution(hostId, targetId, cw, ch, true)
            .then(() => {
              if (cancelled) return;
              void remoteApi.refreshHostTargets(hostId).catch(() => {});
              void remoteApi.requestRemoteKeyframe(hostId).catch(() => {});
            });
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [
    activeDesktopTargetKey,
    activeHost?.host_id,
    activeHost?.connected,
    activeTarget?.id,
    activeTarget?.capabilities.desktop?.is_virtual,
    isTargetRunning,
    isMacTarget,
    activeHiDpiOverride,
    activeSavedResPolicy,
  ]);

  const fitWindowResolution = Boolean(
    activeDesktopSessionKey && fitWindowMap[activeDesktopSessionKey]
  );

  const handleChangeFitWindowResolution = (
    enabled: boolean,
    restoreHostResolution = false
  ) => {
    if (!activeDesktopSessionKey) return;
    setFitWindowMap((prev) => ({ ...prev, [activeDesktopSessionKey]: enabled }));
    if (enabled) {
      lastFitReqRef.current = { key: "", w: 0, h: 0 };
      onResetViewport?.();
      if (stageViewportState.scaleMode !== "adaptive") {
        onChangeStageScaleMode?.("adaptive");
      }
    } else {
      if (autoFitFrom1To1FullscreenRef.current?.sessionKey === activeDesktopSessionKey) {
        autoFitFrom1To1FullscreenRef.current = null;
      }
      if (restoreHostResolution && activeHost?.connected && activeTarget) {
        const restoreHostId = activeHost.host_id;
        const restoreTargetId = activeTarget.id;
        void remoteApi
          .setRemoteDisplayResolution(restoreHostId, restoreTargetId, 0, 0, null)
          .then(() => {
            void remoteApi.refreshHostTargets(restoreHostId).catch(() => {});
            void remoteApi.requestRemoteKeyframe(restoreHostId).catch(() => {});
          })
          .catch(() => {});
      }
    }
    if (activeHost?.connected) {
      void remoteApi.requestRemoteKeyframe(activeHost.host_id).catch(() => {});
    }
  };

  useEffect(() => {
    if (
      !fitWindowResolution ||
      !activeDesktopSessionKey ||
      !activeHost?.connected ||
      !activeTarget ||
      !isTargetRunning
    ) {
      return;
    }
    const hostId = activeHost.host_id;
    const targetId = activeTarget.id;
    let debounceTimer: number | null = null;
    let settleTimer: number | null = null;
    let cancelled = false;

    const applyFitWindow = (immediate: boolean) => {
      if (cancelled) return;
      const wrapEl = stageWrapRef?.current;
      if (!wrapEl) return;
      const dpr = Math.max(1, window.devicePixelRatio || 1);
      const cs = window.getComputedStyle(wrapEl);
      const padX =
        (parseFloat(cs.paddingLeft || "0") || 0) +
        (parseFloat(cs.paddingRight || "0") || 0);
      const padY =
        (parseFloat(cs.paddingTop || "0") || 0) +
        (parseFloat(cs.paddingBottom || "0") || 0);
      const rect = !isCssRotated ? wrapEl.getBoundingClientRect() : null;
      const rawWrapW = Math.max(
        0,
        (rect && rect.width > 0 ? rect.width : wrapEl.clientWidth) - padX
      );
      const rawWrapH = Math.max(
        0,
        (rect && rect.height > 0 ? rect.height : wrapEl.clientHeight) - padY
      );
      let wrapW = isCssRotated ? rawWrapH : rawWrapW;
      let wrapH = isCssRotated ? rawWrapW : rawWrapH;
      if (isFullscreen && typeof window !== "undefined" && window.screen) {
        const rawScrW = window.screen.width || 0;
        const rawScrH = window.screen.height || 0;
        const scrW = isCssRotated ? rawScrH : rawScrW;
        const scrH = isCssRotated ? rawScrW : rawScrH;
        if (
          scrW > 0 &&
          scrH > 0 &&
          (scrW >= scrH) === (wrapW >= wrapH) &&
          (wrapW < scrW * 0.94 || wrapH < scrH * 0.94)
        ) {
          wrapW = scrW;
          wrapH = scrH;
          if (settleTimer === null) {
            settleTimer = window.setTimeout(() => {
              settleTimer = null;
              applyFitWindow(false);
            }, 260);
          }
        }
      }
      if (wrapW < 320 || wrapH < 240) return;

      const physW = Math.max(640, Math.round(wrapW * dpr) & ~1);
      const physH = Math.max(480, Math.round(wrapH * dpr) & ~1);

      let reqW: number;
      let reqH: number;
      let fitHiDpiPref: boolean | null;
      if (isMacTarget) {
        const useMacHiDpi =
          activeHiDpiOverride !== undefined ? activeHiDpiOverride : dpr > 1.35;
        if (useMacHiDpi) {
          let targetW = Math.round(physW / 2) & ~1;
          let targetH = Math.round(physH / 2) & ~1;
          if (targetW > 3840 || targetH > 2400) {
            const factor = Math.min(3840 / targetW, 2400 / targetH);
            targetW = Math.round(targetW * factor) & ~1;
            targetH = Math.round(targetH * factor) & ~1;
          }
          reqW = Math.min(3840, Math.max(800, targetW));
          reqH = Math.min(2400, Math.max(600, targetH));
          fitHiDpiPref = true;
        } else {
          let targetW = physW;
          let targetH = physH;
          if (targetW > 3840 || targetH > 2400) {
            const factor = Math.min(3840 / targetW, 2400 / targetH);
            targetW = Math.round(targetW * factor) & ~1;
            targetH = Math.round(targetH * factor) & ~1;
          }
          reqW = Math.min(3840, Math.max(800, targetW));
          reqH = Math.min(2400, Math.max(600, targetH));
          fitHiDpiPref = false;
        }
      } else {
        let scaledW = physW;
        let scaledH = physH;
        const maxW = 4096;
        const maxH = 2560;
        if (scaledW > maxW || scaledH > maxH) {
          const factor = Math.min(maxW / scaledW, maxH / scaledH);
          scaledW *= factor;
          scaledH *= factor;
        }
        reqW = Math.min(maxW, Math.max(800, Math.round(scaledW) & ~1));
        reqH = Math.min(maxH, Math.max(600, Math.round(scaledH) & ~1));
        fitHiDpiPref = activeHiDpiOverride !== undefined ? activeHiDpiOverride : null;
      }

      const prev = lastFitReqRef.current;
      const deadband = isFullscreen ? 4 : 24;
      if (
        !immediate &&
        prev.key === activeDesktopSessionKey &&
        Math.abs(prev.w - reqW) < deadband &&
        Math.abs(prev.h - reqH) < deadband
      ) {
        return;
      }
      lastFitReqRef.current = { key: activeDesktopSessionKey, w: reqW, h: reqH };

      const fitPermanent = Boolean(
        activeDesktopSessionKey && fitWindowPermanentMap[activeDesktopSessionKey]
      );
      void remoteApi
        .setRemoteDisplayResolution(hostId, targetId, reqW, reqH, fitHiDpiPref, fitPermanent)
        .then(() => {
          if (cancelled) return;
          void remoteApi.refreshHostTargets(hostId).catch(() => {});
          void remoteApi.requestRemoteKeyframe(hostId).catch(() => {});
        })
        .catch(() => {
          if (cancelled) return;
          const shortEdge = Math.min(2160, Math.min(physW, physH));
          void remoteApi
            .setRemoteStreamQuality(
              hostId,
              targetId,
              "ultra",
              targetFps,
              shortEdge,
              customBitrateMbps != null ? Math.round(customBitrateMbps * 1000) : null
            )
            .catch(() => {});
        });
    };

    const scheduleFit = () => {
      if (debounceTimer !== null) {
        window.clearTimeout(debounceTimer);
      }
      debounceTimer = window.setTimeout(() => {
        debounceTimer = null;
        applyFitWindow(false);
      }, 380);
    };

    applyFitWindow(true);
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined" && stageWrapRef?.current) {
      ro = new ResizeObserver(scheduleFit);
      ro.observe(stageWrapRef.current);
    }
    window.addEventListener("resize", scheduleFit, { passive: true });

    return () => {
      cancelled = true;
      if (debounceTimer !== null) {
        window.clearTimeout(debounceTimer);
      }
      if (settleTimer !== null) {
        window.clearTimeout(settleTimer);
      }
      ro?.disconnect();
      window.removeEventListener("resize", scheduleFit);
    };
  }, [
    fitWindowResolution,
    fitWindowPermanentMap,
    activeDesktopSessionKey,
    activeHiDpiOverride,
    activeHost?.host_id,
    activeHost?.connected,
    activeTarget?.id,
    isTargetRunning,
    isMacTarget,
    isFullscreen,
    cssRotated90,
    targetFps,
    customBitrateMbps,
    stageWrapRef,
  ]);

  const canChangeResolution = isDesktopTarget;
  const isOneToOneFullscreen = Boolean(
    isFullscreen &&
      (oneToOneFullscreenActive ||
        (canChangeResolution
          ? fitWindowResolution && stageViewportState.scaleMode === "adaptive"
          : stageViewportState.scaleMode === "actual_1_1"))
  );

  const cleanupOneToOneFullscreen = () => {
    setOneToOneFullscreenActive(false);
    const autoFit = autoFitFrom1To1FullscreenRef.current;
    if (autoFit) {
      autoFitFrom1To1FullscreenRef.current = null;
      setFitWindowMap((prev) => ({ ...prev, [autoFit.sessionKey]: false }));
      lastFitReqRef.current = { key: "", w: 0, h: 0 };
      const savedForSession = savedResPolicies[autoFit.sessionKey] ?? null;
      const restoreW =
        savedForSession && savedForSession.kind !== "fit_window" && savedForSession.width > 0
          ? savedForSession.width
          : 0;
      const restoreH =
        savedForSession && savedForSession.kind !== "fit_window" && savedForSession.height > 0
          ? savedForSession.height
          : 0;
      const restoreHi =
        restoreW > 0 && restoreH > 0 ? savedForSession?.hiDpi ?? null : null;
      void remoteApi
        .setRemoteDisplayResolution(
          autoFit.hostId,
          autoFit.targetId,
          restoreW,
          restoreH,
          restoreHi,
          false
        )
        .then(() => {
          setDisplayModesRefreshNonce((n) => n + 1);
          void remoteApi.refreshHostTargets(autoFit.hostId).catch(() => {});
          void remoteApi.requestRemoteKeyframe(autoFit.hostId).catch(() => {});
        })
        .catch(() => {});
    }
    const prevScale = autoScaleFrom1To1FullscreenRef.current;
    if (prevScale) {
      autoScaleFrom1To1FullscreenRef.current = null;
      onChangeStageScaleMode?.(prevScale);
    }
  };

  useEffect(() => {
    if (wasFullscreenRef.current && !isFullscreen) {
      cleanupOneToOneFullscreen();
    }
    wasFullscreenRef.current = isFullscreen;
  });

  const handleToggleOneToOneFullscreen = () => {
    if (isOneToOneFullscreen) {
      cleanupOneToOneFullscreen();
      void remoteApi.setWindowFullscreen(false).then(setIsFullscreen);
      return;
    }
    setOneToOneFullscreenActive(true);
    if (canChangeResolution && activeDesktopSessionKey && activeHost && activeTarget) {
      if (!fitWindowResolution) {
        autoFitFrom1To1FullscreenRef.current = {
          sessionKey: activeDesktopSessionKey,
          hostId: activeHost.host_id,
          targetId: activeTarget.id,
        };
        setFitWindowMap((prev) => ({ ...prev, [activeDesktopSessionKey]: true }));
      }
      lastFitReqRef.current = { key: "", w: 0, h: 0 };
      onResetViewport?.();
      if (stageViewportState.scaleMode !== "adaptive") {
        onChangeStageScaleMode?.("adaptive");
      }
    } else {
      if (stageViewportState.scaleMode !== "actual_1_1") {
        autoScaleFrom1To1FullscreenRef.current = stageViewportState.scaleMode;
      }
      onChangeStageScaleMode?.("actual_1_1");
      onChangeStagePanOffset?.({ x: 0, y: 0 });
    }
    if (!isFullscreen) {
      void remoteApi
        .setWindowFullscreen(true)
        .then((fs) => {
          setIsFullscreen(fs);
          if (!fs) {
            cleanupOneToOneFullscreen();
          }
        })
        .catch(() => {
          cleanupOneToOneFullscreen();
        });
    } else if (activeHost?.connected) {
      void remoteApi.requestRemoteKeyframe(activeHost.host_id).catch(() => {});
    }
  };

  const toggleFullscreen = () => {
    void remoteApi.setWindowFullscreen(!isFullscreen).then(setIsFullscreen);
  };

  const activeFrameW = Math.max(
    1,
    streamStats.w || activeTarget?.resolution[0] || 1920
  );
  const activeFrameH = Math.max(
    1,
    streamStats.h || activeTarget?.resolution[1] || 1080
  );
  const effDisplayW =
    isCssRotated
      ? displayFrameSize.height || (typeof window !== "undefined" ? window.innerHeight : 900)
      : displayFrameSize.width || (typeof window !== "undefined" ? window.innerWidth : 1440);
  const effDisplayH =
    isCssRotated
      ? displayFrameSize.width || (typeof window !== "undefined" ? window.innerWidth : 1440)
      : displayFrameSize.height ||
        (typeof window !== "undefined" ? Math.max(240, window.innerHeight - 38) : 862);

  const desktopStageMetrics: StageViewportMetrics | null =
    !isMobile &&
    (isDesktopTarget || stageViewportState.scaleMode !== "adaptive") &&
    activeHost &&
    activeTarget
      ? computeStageViewportMetrics({
          displayWidth: effDisplayW,
          displayHeight: effDisplayH,
          frameWidth: activeFrameW,
          frameHeight: activeFrameH,
          dpr: liveDpr,
          state: stageViewportState,
          fitWindowResolution,
          cssRotated90,
        })
      : null;

  if (stageMetricsRef) {
    stageMetricsRef.current = desktopStageMetrics;
  }

  // Keep pan/zoom cleanly clamped or centered when monitor resolution or aspect orientation changes
  // (e.g. switching `16:9` landscape -> `9:16` vertical secondary monitor or changing display mode).
  const prevTargetOrientationRef = useRef<{ key: string; isPortrait: boolean }>({
    key: "",
    isPortrait: false,
  });
  useEffect(() => {
    if (!desktopStageMetrics || !onChangeStagePanOffset) return;
    const targetKey = `${activeHost?.host_id ?? ""}::${activeTarget?.id ?? ""}`;
    const isPortrait = activeFrameH > activeFrameW;
    const prev = prevTargetOrientationRef.current;
    prevTargetOrientationRef.current = { key: targetKey, isPortrait };

    if (prev.key === targetKey && prev.isPortrait !== isPortrait) {
      if (stageViewportState.panOffset.x !== 0 || stageViewportState.panOffset.y !== 0) {
        onChangeStagePanOffset({ x: 0, y: 0 });
      }
      return;
    }

    const clamped = desktopStageMetrics.panOffset;
    if (
      Math.abs(clamped.x - stageViewportState.panOffset.x) > 0.5 ||
      Math.abs(clamped.y - stageViewportState.panOffset.y) > 0.5
    ) {
      onChangeStagePanOffset(clamped);
    }
  }, [
    activeHost?.host_id,
    activeTarget?.id,
    activeFrameW,
    activeFrameH,
    effDisplayW,
    effDisplayH,
    liveDpr,
    desktopStageMetrics,
    stageViewportState.panOffset.x,
    stageViewportState.panOffset.y,
    onChangeStagePanOffset,
  ]);

  const useDesktopViewportEngine = Boolean(desktopStageMetrics);
  const effectiveObstaclePx = mobileKeyboardOpen
    ? Math.max(keyboardObstaclePx, keyboardInsetPx)
    : keyboardInsetPx;
  const isMobileKeyboardOccluding = Boolean(
    isMobile &&
      isDesktopTarget &&
      (mobileKeyboardOpen || softKeyboardVisible || effectiveObstaclePx > 0)
  );
  // In landscape on mobile, never crush the 16:9 desktop into a tiny postage stamp above the IME;
  // instead keep its full un-occluded landscape width/height and overlay + auto-pan above the IME.
  const useLandscapeOverlayIme = Boolean(
    isMobileKeyboardOccluding && isLandscapeStage && !isCssRotated
  );
  const activeFitBox = (() => {
    if (displayFrameSize.width > 0 && displayFrameSize.height > 0) {
      let fitAvailW = displayFrameSize.width;
      let fitAvailH = displayFrameSize.height;
      if (useLandscapeOverlayIme) {
        const sameOrient =
          unoccludedFrameSize.width > 0 &&
          unoccludedFrameSize.height > 0 &&
          (unoccludedFrameSize.width >= unoccludedFrameSize.height) ===
            (displayFrameSize.width >= displayFrameSize.height);
        const rootH =
          typeof window !== "undefined"
            ? Number((window as { __KUKU_ROOT_HEIGHT__?: number }).__KUKU_ROOT_HEIGHT__ || 0)
            : 0;
        if (sameOrient) {
          fitAvailW = Math.max(fitAvailW, unoccludedFrameSize.width);
          fitAvailH = Math.max(fitAvailH, unoccludedFrameSize.height);
        } else if (rootH > fitAvailH) {
          fitAvailH = rootH;
        }
      }
      const fitScale = Math.min(fitAvailW / activeFrameW, fitAvailH / activeFrameH);
      const fitW = Math.max(1, Math.min(fitAvailW, Math.round(activeFrameW * fitScale)));
      const fitH = Math.max(
        1,
        Math.min(fitAvailH, Math.round((fitW * activeFrameH) / Math.max(1, activeFrameW)))
      );
      return { width: fitW, height: fitH };
    }
    return null;
  })();

  const effFitW =
    activeFitBox?.width ??
    (() => {
      if (typeof window === "undefined") return 390;
      const fbW = Math.max(1, isCssRotated ? window.innerHeight : window.innerWidth);
      const fbH = Math.max(1, isCssRotated ? window.innerWidth : window.innerHeight);
      const fitScale = Math.min(fbW / activeFrameW, fbH / activeFrameH);
      return Math.max(1, Math.round(activeFrameW * fitScale));
    })();
  const effFitH =
    activeFitBox?.height ??
    Math.max(1, Math.round((effFitW * activeFrameH) / Math.max(1, activeFrameW)));

  const rawLandscapeVisibleH = Math.max(
    48,
    (displayFrameSize.height || effFitH) - (useLandscapeOverlayIme ? effectiveObstaclePx : 0)
  );
  const effMobileWrapW = Math.max(displayFrameSize.width || effFitW, effFitW);
  const effMobileWrapH = useLandscapeOverlayIme
    ? Math.max(displayFrameSize.height || effFitH, effFitH)
    : displayFrameSize.height || effFitH;
  const normalizedBottomObstaclePx = useLandscapeOverlayIme
    ? Math.max(0, effMobileWrapH - rawLandscapeVisibleH)
    : 0;
  const normalizedRightObstaclePx =
    isMobileKeyboardOccluding && cssRotDeg === 90 ? keyboardInsetPx : 0;

  useEffect(() => {
    onMobileObstacleMetricsChange?.({
      bottomObstaclePx: normalizedBottomObstaclePx,
      rightObstaclePx: normalizedRightObstaclePx,
      effWrapW: effMobileWrapW,
      effWrapH: effMobileWrapH,
      effBoxW: effFitW,
      effBoxH: effFitH,
    });
  }, [
    onMobileObstacleMetricsChange,
    normalizedBottomObstaclePx,
    normalizedRightObstaclePx,
    effMobileWrapW,
    effMobileWrapH,
    effFitW,
    effFitH,
  ]);

  // Automatically reveal the active cursor / tapped text input box in the clear strip above the
  // landscape soft keyboard when the IME opens or resizes, and restore 1x pan when it closes.
  useEffect(() => {
    if (!isMobile || !isDesktopTarget || !onApplyMobileViewportPan) return;
    const curVp = viewportLiveRef?.current ?? localViewportFallbackRef.current;
    if (useLandscapeOverlayIme && normalizedBottomObstaclePx > 12) {
      wasMobileKeyboardOccludingRef.current = true;
      const liveVc = virtualCursorLiveRef?.current ?? virtualCursor;
      const focusNorm =
        desktopTouchMode === "trackpad" && liveVc?.visible
          ? { x: liveVc.x, y: liveVc.y }
          : lastDesktopFocusNormRef?.current ?? { x: 0.5, y: 0.5 };
      const stageOffsetTop = Math.max(0, (effMobileWrapH - effFitH) / 2);
      const stageOffsetLeft = Math.max(0, (effMobileWrapW - effFitW) / 2);
      const revealed = panViewportToRevealPoint(
        focusNorm.x,
        focusNorm.y,
        curVp,
        effFitW,
        effFitH,
        effMobileWrapW,
        effMobileWrapH,
        normalizedBottomObstaclePx,
        normalizedRightObstaclePx,
        stageOffsetTop,
        stageOffsetLeft
      );
      if (
        Math.abs(revealed.panX - curVp.panX) > 0.002 ||
        Math.abs(revealed.panY - curVp.panY) > 0.002
      ) {
        onApplyMobileViewportPan(revealed, true);
      }
      return;
    }
    if (!isMobileKeyboardOccluding && wasMobileKeyboardOccludingRef.current) {
      wasMobileKeyboardOccludingRef.current = false;
      if (curVp.zoom <= 1.005) {
        if (Math.abs(curVp.panX) > 0.002 || Math.abs(curVp.panY) > 0.002) {
          onApplyMobileViewportPan({ zoom: 1, panX: 0, panY: 0 }, true);
        }
      } else {
        const reclamped = clampViewport(
          curVp,
          effFitW,
          effFitH,
          effMobileWrapW,
          effMobileWrapH,
          0,
          0
        );
        if (
          Math.abs(reclamped.panX - curVp.panX) > 0.002 ||
          Math.abs(reclamped.panY - curVp.panY) > 0.002
        ) {
          onApplyMobileViewportPan(reclamped, true);
        }
      }
    }
  }, [
    isMobile,
    isDesktopTarget,
    useLandscapeOverlayIme,
    isMobileKeyboardOccluding,
    normalizedBottomObstaclePx,
    normalizedRightObstaclePx,
    effFitW,
    effFitH,
    effMobileWrapW,
    effMobileWrapH,
    desktopTouchMode,
    virtualCursor,
    virtualCursorLiveRef,
    lastDesktopFocusNormRef,
    viewportLiveRef,
    onApplyMobileViewportPan,
  ]);

  const liveVp = viewportLiveRef?.current ?? viewport;
  const mobilePhysScale = (effFitW * liveVp.zoom * liveDpr) / activeFrameW;
  const effectivePhysScale = useDesktopViewportEngine
    ? (desktopStageMetrics?.effectivePhysicalScale ?? 1.0)
    : mobilePhysScale;
  const isPixelatedNow = useDesktopViewportEngine
    ? Boolean(desktopStageMetrics?.isPixelated)
    : isDesktopTarget && isMobileCrispPixelated(mobilePhysScale, liveVp.zoom);
  useEffect(() => {
    onPixelatedChange?.(isPixelatedNow);
  }, [isPixelatedNow, onPixelatedChange]);

  const realDpr =
    typeof window !== "undefined"
      ? Math.max(1, window.devicePixelRatio || 1)
      : Math.max(1, liveDpr);
  const streamWForMobile1To1 = Math.max(
    activeFrameW,
    activeTarget?.resolution[0] ?? 0
  );
  const mobileNative1To1Zoom =
    streamWForMobile1To1 / realDpr / Math.max(1, effFitW);
  const clampedMobile1To1Zoom = Math.min(5, Math.max(1, mobileNative1To1Zoom));
  const isMobileNative1To1 =
    mobileNative1To1Zoom > 1.02
      ? Math.abs(liveVp.zoom - clampedMobile1To1Zoom) <= 0.05
      : mobileNative1To1Forced;

  useEffect(() => {
    if (
      mobileNative1To1Forced &&
      mobileNative1To1Zoom > 1.02 &&
      Math.abs(liveVp.zoom - clampedMobile1To1Zoom) > 0.08
    ) {
      setMobileNative1To1Forced(false);
    }
  }, [
    mobileNative1To1Forced,
    mobileNative1To1Zoom,
    liveVp.zoom,
    clampedMobile1To1Zoom,
  ]);

  const handleToggleMobileNative1To1 = () => {
    if (isMobileNative1To1) {
      setMobileNative1To1Forced(false);
      if (onApplyMobileViewportPan) {
        onApplyMobileViewportPan({ zoom: 1, panX: 0, panY: 0 }, true);
      } else {
        onResetViewport?.();
      }
      return;
    }
    setMobileNative1To1Forced(true);
    const nextVp = clampViewport(
      { zoom: clampedMobile1To1Zoom, panX: 0, panY: 0 },
      effFitW,
      effFitH,
      effMobileWrapW,
      effMobileWrapH,
      normalizedBottomObstaclePx,
      normalizedRightObstaclePx
    );
    onApplyMobileViewportPan?.(nextVp, true);
    if (activeHost?.connected) {
      void remoteApi.requestRemoteKeyframe(activeHost.host_id).catch(() => {});
    }
  };

  const mobileMatchedPhysDims = (() => {
    if (typeof window === "undefined") {
      return { physLong: 1920, physShort: 1080 };
    }
    const winW = window.innerWidth || window.screen?.width || 800;
    const winH = window.innerHeight || window.screen?.height || 400;
    const rawLong = Math.round(Math.max(winW, winH) * realDpr) & ~1;
    const rawShort = Math.round(Math.min(winW, winH) * realDpr) & ~1;
    let physLong = Math.max(800, rawLong);
    let physShort = Math.max(600, rawShort);
    if (physLong > 4096 || physShort > 2560) {
      const scale = Math.min(4096 / physLong, 2560 / physShort);
      physLong = Math.max(800, Math.round(physLong * scale) & ~1);
      physShort = Math.max(600, Math.round(physShort * scale) & ~1);
    }
    return { physLong, physShort };
  })();
  const mobileMatchedScreenLabel = `${mobileMatchedPhysDims.physLong}×${mobileMatchedPhysDims.physShort}`;

  const executeDisplayResolutionWithScope = async (
    spec: DisplayResolutionRequestSpec,
    scope: DisplayResolutionScope
  ) => {
    if (!isDesktopTarget || !activeHost?.connected || !activeTarget) {
      setPendingResScopeSpec(null);
      return;
    }
    const hostId = activeHost.host_id;
    const targetId = activeTarget.id;
    const wirePermanent = scope === "permanent";

    if (spec.kind === "fit_window") {
      commitDisplayResolutionPolicyChoice({
        hostId,
        targetId,
        scope,
        spec,
        hostAckPermanent: true,
      });
      if (activeDesktopSessionKey) {
        setFitWindowPermanentMap((prev) => ({
          ...prev,
          [activeDesktopSessionKey]: wirePermanent,
        }));
      }
      setPendingResScopeSpec(null);
      handleChangeFitWindowResolution(true, false);
      const fitLabel = t("stage.proHostDisplayResFitWindow");
      onShowToast?.(
        t(
          scope === "permanent"
            ? "stage.resScopeToastPermanent"
            : scope === "on_connect"
            ? "stage.resScopeToastOnConnect"
            : "stage.resScopeToastTemp",
          { res: fitLabel }
        )
      );
      return;
    }

    setApplyingResScope(true);
    try {
      if (activeDesktopSessionKey) {
        setFitWindowMap((prev) =>
          prev[activeDesktopSessionKey] ? { ...prev, [activeDesktopSessionKey]: false } : prev
        );
        setFitWindowPermanentMap((prev) =>
          prev[activeDesktopSessionKey] ? { ...prev, [activeDesktopSessionKey]: false } : prev
        );
      }

      if (spec.kind === "restore") {
        if (activeDesktopTargetKey) {
          setSessionPinnedResShortMap((prev) => ({ ...prev, [activeDesktopTargetKey]: 0 }));
        }
        await remoteApi.setRemoteDisplayResolution(
          hostId,
          targetId,
          0,
          0,
          null,
          wirePermanent
        );
        commitDisplayResolutionPolicyChoice({
          hostId,
          targetId,
          scope,
          spec,
          hostAckPermanent: true,
        });
        const fresh = await remoteApi.listRemoteDisplayModes(hostId, targetId).catch(() => null);
        setDisplayModesRefreshNonce((n) => n + 1);
        void remoteApi.refreshHostTargets(hostId).catch(() => {});
        void remoteApi.requestRemoteKeyframe(hostId).catch(() => {});
        const applied = fresh?.current ?? activeTarget.resolution;
        onShowToast?.(
          scope !== "temporary" && activeSavedResPolicy
            ? t("stage.resScopeToastRuleCleared")
            : t("stage.proHostDisplayResRestoredToast", {
                res: `${applied[0]}×${applied[1]}`,
              })
        );
        setPendingResScopeSpec(null);
        return;
      }

      if (spec.kind === "match_mobile") {
        if (isMacTarget) {
          handleChangeHiDpiOverride(true);
        }
        setMobileNative1To1Forced(false);
        if (onApplyMobileViewportPan) {
          onApplyMobileViewportPan({ zoom: 1, panX: 0, panY: 0 }, true);
        } else {
          onResetViewport?.();
        }
      } else if (typeof spec.hiDpi === "boolean") {
        handleChangeHiDpiOverride(spec.hiDpi);
      }

      if (activeDesktopTargetKey && spec.width > 0 && spec.height > 0) {
        const backingFactor = isMacTarget && spec.hiDpi ? 2 : 1;
        const minShort = Math.min(2160, Math.min(spec.width, spec.height) * backingFactor);
        setSessionPinnedResShortMap((prev) => ({ ...prev, [activeDesktopTargetKey]: minShort }));
      }

      const detail = await remoteApi.setRemoteDisplayResolution(
        hostId,
        targetId,
        spec.width,
        spec.height,
        spec.hiDpi,
        wirePermanent
      );
      const fresh = await remoteApi.listRemoteDisplayModes(hostId, targetId).catch(() => null);
      const ackPerm = wirePermanent
        ? didHostAckPermanentResolution(detail, fresh?.original ?? null, fresh?.current ?? null)
        : undefined;
      commitDisplayResolutionPolicyChoice({
        hostId,
        targetId,
        scope,
        spec,
        hostAckPermanent: ackPerm,
      });
      setDisplayModesRefreshNonce((n) => n + 1);
      void remoteApi.refreshHostTargets(hostId).catch(() => {});
      void remoteApi.requestRemoteKeyframe(hostId).catch(() => {});

      const applied = fresh?.current ?? [spec.width, spec.height];
      const hiApplied = fresh?.current_hi_dpi ?? Boolean(spec.hiDpi);
      const resLabel =
        spec.kind === "match_mobile" && isMacTarget
          ? `${applied[0] * 2}×${applied[1] * 2} (HiDPI)`
          : `${applied[0]}×${applied[1]}${hiApplied ? " (HiDPI)" : ""}`;
      onShowToast?.(
        t(
          scope === "permanent"
            ? "stage.resScopeToastPermanent"
            : scope === "on_connect"
            ? "stage.resScopeToastOnConnect"
            : "stage.resScopeToastTemp",
          { res: resLabel }
        )
      );
      setPendingResScopeSpec(null);
    } catch (err) {
      if (spec.width > 0 && spec.height > 0) {
        const shortEdge = Math.min(2160, Math.min(spec.width, spec.height));
        void remoteApi
          .setRemoteStreamQuality(
            hostId,
            targetId,
            "ultra",
            targetFps,
            shortEdge,
            customBitrateMbps != null ? Math.round(customBitrateMbps * 1000) : null
          )
          .catch(() => {});
      }
      onShowToast?.(localizeRemoteError(err, t));
      setPendingResScopeSpec(null);
    } finally {
      setApplyingResScope(false);
    }
  };

  const handleRequestDisplayResolution = (spec: DisplayResolutionRequestSpec) => {
    if (!isDesktopTarget || !activeHost?.connected || !activeTarget) return;
    if (spec.kind === "restore" && activeSavedResPolicy?.scope !== "on_connect") {
      void executeDisplayResolutionWithScope(spec, "temporary");
      return;
    }
    setPendingResScopeSpec(spec);
  };

  const handleClearDisplayResolutionPolicy = () => {
    if (!activeHost || !activeTarget) return;
    clearSavedDisplayResolutionPolicy(activeHost.host_id, activeTarget.id);
    onShowToast?.(t("stage.resScopeToastRuleCleared"));
  };

  const handleMatchMobileScreenResolution = async () => {
    if (!isDesktopTarget || !activeHost?.connected || !activeTarget) return;
    const { physLong, physShort } = mobileMatchedPhysDims;
    const reqW = isMacTarget
      ? Math.min(3840, Math.max(800, Math.round(physLong / 2) & ~1))
      : Math.min(4096, Math.max(800, physLong));
    const reqH = isMacTarget
      ? Math.min(2400, Math.max(600, Math.round(physShort / 2) & ~1))
      : Math.min(2560, Math.max(600, physShort));
    const reqHiDpi = isMacTarget ? true : null;
    handleRequestDisplayResolution({
      kind: "match_mobile",
      width: reqW,
      height: reqH,
      hiDpi: reqHiDpi,
      displayLabel: isMacTarget ? `${reqW * 2}×${reqH * 2} (HiDPI)` : `${reqW}×${reqH}`,
    });
  };

  const stageForceNative1To1 = isMobile
    ? Boolean(
        isMobileNative1To1 ||
          mobileNative1To1Forced ||
          (mobilePhysScale >= 0.95 && liveVp.zoom > 1.05)
      )
    : Boolean(
        oneToOneFullscreenActive ||
          stageViewportState.scaleMode === "actual_1_1" ||
          (stageViewportState.scaleMode === "custom" &&
            stageViewportState.customPhysicalScale >= 0.95)
      );
  const pinnedSessionShortPx = activeDesktopTargetKey
    ? sessionPinnedResShortMap[activeDesktopTargetKey] ?? 0
    : 0;
  const stageMinAutoShortPx =
    !isMobile && fitWindowResolution
      ? Math.round(Math.min(effDisplayW, effDisplayH) * realDpr)
      : pinnedSessionShortPx;

  useEffect(() => {
    onStageStreamHintChange?.({
      forceNative1To1: stageForceNative1To1,
      minAutoShortPx: stageMinAutoShortPx,
    });
  }, [
    onStageStreamHintChange,
    stageForceNative1To1,
    stageMinAutoShortPx,
  ]);

  const isDesktopOverflowing = Boolean(desktopStageMetrics?.isOverflowing);
  const handPanActive = Boolean(
    !isMobile &&
      isDesktopTarget &&
      !relativeMouseLocked &&
      (handToolActive || (spacePanHeld && isDesktopOverflowing))
  );

  useEffect(() => {
    if (!handPanActive && handDragRef.current.active) {
      handDragRef.current.active = false;
      setHandDragging(false);
    }
  }, [handPanActive]);

  const showMinimapOverlay = Boolean(
    !isMobile &&
      isDesktopTarget &&
      desktopStageMetrics?.isOverflowing &&
      minimapEnabled &&
      hasFirstFrame &&
      activeTarget?.status !== "stopped" &&
      activeTarget?.status !== "failed"
  );

  useEffect(() => {
    onMinimapVisibilityChange?.(showMinimapOverlay);
  }, [showMinimapOverlay, onMinimapVisibilityChange]);

  // Expose active host displays (Display 1 / Display 2 / virtual displays) for quick switching
  const switchableTargets: Array<{ host: ConnectedHostView; target: RemoteTargetSummary }> =
    activeHost ? activeHost.targets.map((tg) => ({ host: activeHost, target: tg })) : [];

  const desktopLockedPointerActive = Boolean(!isMobile && isDesktopTarget && relativeMouseLocked);
  const shouldForwardLockedMainEvent = (target: EventTarget | null) =>
    desktopLockedPointerActive && !stageWrapRef?.current?.contains(target as Node);

  return (
    <main
      className={`kr-stage-main${!isMobile ? " kr-desktop-pro-stage" : ""}${
        isLandscapeStage ? " kr-landscape-mode" : ""
      }${
        cssRotDeg === 90
          ? " kr-css-rotated-90"
          : cssRotDeg === -90
          ? " kr-css-rotated-neg-90"
          : ""
      }`}
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        background: !isMobile && activeHost && activeTarget ? "#000000" : "var(--bg-stage-grad)",
        display: "flex",
        flexDirection: "column",
        position: "relative",
        cursor: desktopLockedPointerActive ? "none" : undefined,
      }}
      onPointerDown={(e) => {
        if (shouldForwardLockedMainEvent(e.target)) {
          onCanvasPointer("down", e);
        }
      }}
      onPointerMove={(e) => {
        if (shouldForwardLockedMainEvent(e.target)) {
          onCanvasPointer("move", e);
        }
      }}
      onPointerUp={(e) => {
        if (shouldForwardLockedMainEvent(e.target)) {
          onCanvasPointer("up", e);
        }
      }}
      onPointerCancel={(e) => {
        if (shouldForwardLockedMainEvent(e.target)) {
          onCanvasPointer("up", e);
        }
      }}
      onWheel={(e) => {
        if (shouldForwardLockedMainEvent(e.target)) {
          onCanvasWheel?.(e);
        }
      }}
      onContextMenu={(e) => {
        if (desktopLockedPointerActive) {
          e.preventDefault();
        }
      }}
      onDragEnter={(e) => {
        if (!activeHost?.connected || !onStageDragOverChange) return;
        const hasFiles = Array.from(e.dataTransfer?.types ?? []).includes("Files");
        if (!hasFiles) return;
        e.preventDefault();
        html5DragDepthRef.current += 1;
        onStageDragOverChange(true);
      }}
      onDragOver={(e) => {
        if (!activeHost?.connected) return;
        const hasFiles = Array.from(e.dataTransfer?.types ?? []).includes("Files");
        if (!hasFiles) return;
        e.preventDefault();
        if (e.dataTransfer) {
          e.dataTransfer.dropEffect = "copy";
        }
        onStageDragOverChange?.(true);
      }}
      onDragLeave={(e) => {
        if (!onStageDragOverChange) return;
        const hasFiles = Array.from(e.dataTransfer?.types ?? []).includes("Files");
        if (!hasFiles) return;
        html5DragDepthRef.current = Math.max(0, html5DragDepthRef.current - 1);
        if (html5DragDepthRef.current === 0) {
          onStageDragOverChange(false);
        }
      }}
      onDrop={(e) => {
        html5DragDepthRef.current = 0;
        onStageDragOverChange?.(false);
        if (!activeHost?.connected || !onStageHtml5Drop) return;
        const dropped = Array.from(e.dataTransfer?.files ?? []);
        if (dropped.length === 0) return;
        e.preventDefault();
        e.stopPropagation();
        onStageHtml5Drop(dropped);
      }}
    >
      {/* KuKu Pro Clean Integrated Desktop Tab Bar & Control Center */}
      {!isMobile && activeTarget != null && (
        <DesktopStageBar
          t={t}
          account={account}
          singleWindowMode={singleWindowMode}
          isFullscreen={isFullscreen}
          onToggleFullscreen={toggleFullscreen}
          isOneToOneFullscreen={isOneToOneFullscreen}
          onToggleOneToOneFullscreen={handleToggleOneToOneFullscreen}
          activeHost={activeHost}
          activeTarget={activeTarget}
          isDesktopTarget={isDesktopTarget}
          isMacTarget={isMacTarget}
          isTargetRunning={isTargetRunning}
          switchableTargets={switchableTargets}
          onSelectTarget={onSelectTarget}
          onRefreshHosts={onRefreshHosts}
          onShowToast={onShowToast}
          onCloseTab={() => {
            onDisconnectSession?.();
          }}
          onBackToDevices={onBackToDevices}
          streamStats={streamStats}
          hasFirstFrame={hasFirstFrame}
          streamStale={streamStale}
          sessionTrafficBytes={sessionTrafficBytes}
          liveRttMs={liveRttMs}
          udpFastActive={udpFastActive}
          activeCodecLabel={activeCodecLabel}
          liveSpeedKbps={liveSpeedKbps}
          autoEquilibriumTier={autoEquilibriumTier}
          pipelineDiag={pipelineDiag}
          showHudStats={showHudStats}
          onToggleShowHudStats={handleToggleShowHudStats}
          qualityPreset={qualityPreset}
          targetFps={targetFps}
          fpsAuto={fpsAuto}
          customBitrateMbps={customBitrateMbps}
          onChangeQualityPreset={onChangeQualityPreset}
          onChangeTargetFps={onChangeTargetFps}
          onApplyStreamQuality={onApplyStreamQuality}
          relativeMouseLocked={relativeMouseLocked}
          onToggleRelativeMouse={onToggleRelativeMouse}
          pointerSpeed={pointerSpeed}
          onChangePointerSpeed={onChangePointerSpeed}
          stageScaleMode={stageViewportState.scaleMode}
          customPhysicalScale={stageViewportState.customPhysicalScale}
          effectivePhysicalScale={desktopStageMetrics?.effectivePhysicalScale ?? 1.0}
          isStageOverflowing={Boolean(desktopStageMetrics?.isOverflowing)}
          onChangeStageScaleMode={(mode) => {
            if (fitWindowResolution && mode !== "adaptive") {
              handleChangeFitWindowResolution(false);
            }
            onChangeStageScaleMode?.(mode);
          }}
          onChangeCustomPhysicalScale={(s) => {
            if (fitWindowResolution) {
              handleChangeFitWindowResolution(false);
            }
            onChangeCustomPhysicalScale?.(s);
          }}
          handToolActive={handToolActive}
          spacePanHeld={spacePanHeld && isDesktopOverflowing}
          onToggleHandTool={onToggleHandTool}
          minimapEnabled={minimapEnabled}
          onToggleMinimap={onToggleMinimap}
          toolbarForceRevealed={toolbarForceRevealed}
          viewOnlyMode={viewOnlyMode}
          onToggleViewOnlyMode={onToggleViewOnlyMode}
          smartMacWinMap={smartMacWinMap}
          onToggleSmartMacWinMap={onToggleSmartMacWinMap}
          captureSystemShortcuts={captureSystemShortcuts}
          onToggleCaptureSystemShortcuts={onToggleCaptureSystemShortcuts}
          trackpadGesturePassthrough={trackpadGesturePassthrough}
          onToggleTrackpadGesturePassthrough={onToggleTrackpadGesturePassthrough}
          cssRotated90={cssRotated90}
          onToggleRotateScreen={onToggleRotateScreen}
          viewport={viewport}
          onResetViewport={onResetViewport}
          gamepadConnected={gamepadConnected}
          activeKeymap={activeKeymap}
          presets={presets}
          onToggleKeymapMaster={onToggleKeymapMaster}
          stickyModifiers={stickyModifiers}
          onToggleStickyModifier={onToggleStickyModifier}
          onTapVirtualHidKey={(u) => onTapVirtualHidKey?.(u)}
          onSendKeyCombo={onSendKeyCombo}
          onSendNav={onSendNav}
          onStopTarget={onStopTarget}
          quickTextInput={quickTextInput}
          setQuickTextInput={setQuickTextInput}
          onSendText={onSendText}
          autoClipboard={autoClipboard}
          onToggleAutoClipboard={onToggleAutoClipboard}
          onPushClipboard={onPushClipboard}
          onPullClipboard={onPullClipboard}
          onOpenFileTransfer={onOpenFileTransfer}
          remoteAudioEnabled={remoteAudioEnabled}
          onToggleRemoteAudio={onToggleRemoteAudio}
          hostMuted={hostMuted}
          onToggleHostMuted={onToggleHostMuted}
          blackoutEnabled={blackoutEnabled}
          onToggleBlackout={onToggleBlackout}
          lockHostOnExit={lockHostOnExit}
          onToggleLockHostOnExit={onToggleLockHostOnExit}
          fitWindowResolution={fitWindowResolution}
          onChangeFitWindowResolution={handleChangeFitWindowResolution}
          hiDpiOverride={activeHiDpiOverride}
          onChangeHiDpiOverride={handleChangeHiDpiOverride}
          savedDisplayResPolicy={activeSavedResPolicy}
          displayModesRefreshNonce={displayModesRefreshNonce}
          onRequestDisplayResolution={handleRequestDisplayResolution}
          onClearDisplayResolutionPolicy={handleClearDisplayResolutionPolicy}
          hostCursorHidden={hostCursorHidden}
          onToggleHostCursorHidden={onToggleHostCursorHidden}
          onTrackVirtualDisplay={onTrackVirtualDisplay}
          onUntrackVirtualDisplay={onUntrackVirtualDisplay}
          onDisconnectSession={onDisconnectSession}
          remoteHostUpdateStatus={remoteHostUpdateStatus}
          onUpdateRemoteHostUpdateStatus={onUpdateRemoteHostUpdateStatus}
        />
      )}

      {activeHost && activeTarget ? (
        (() => {
          const frameW = Math.max(1, streamStats.w || activeTarget.resolution[0] || 1920);
          const frameH = Math.max(1, streamStats.h || activeTarget.resolution[1] || 1080);
          const isStopped = activeTarget.status === "stopped" || activeTarget.status === "failed";
          const isStarting = activeTarget.status === "starting";
          const isHandoffHolding = Boolean(handoffHold);
          const isAutoReconnecting = Boolean(
            !isHandoffHolding &&
              reconnectStatus &&
              (reconnectStatus.active || reconnectStatus.exhausted)
          );
          const showPreFrameCard =
            (isStopped || !hasFirstFrame) && !isAutoReconnecting && !isHandoffHolding;

          return (
            <>
              <div
                style={{
                  display: "flex",
                  flex: 1,
                  minWidth: 0,
                  minHeight: 0,
                  overflow: "hidden",
                  position: "relative",
                }}
              >
              {/* Full-Screen Viewport Surface: acts as a full-bleed trackpad & pinch-zoom area on mobile */}
              <div
                ref={stageWrapRef}
                className="kr-stage-viewport-wrap"
                style={{
                  position: "relative",
                  alignItems:
                    useLandscapeOverlayIme &&
                    activeFitBox &&
                    displayFrameSize.height > 0 &&
                    activeFitBox.height > displayFrameSize.height + 2
                      ? "flex-start"
                      : undefined,
                  cursor: handPanActive
                    ? handDragging
                      ? "grabbing"
                      : "grab"
                    : desktopLockedPointerActive
                    ? "none"
                    : undefined,
                  paddingBottom:
                    !useLandscapeOverlayIme && effectiveObstaclePx > 0 && !isCssRotated
                      ? `${effectiveObstaclePx}px`
                      : mobileKeyboardOpen && isCssRotated && effectiveObstaclePx > keyboardInsetPx
                      ? `${effectiveObstaclePx - keyboardInsetPx}px`
                      : undefined,
                  paddingLeft:
                    keyboardInsetPx > 0 && cssRotDeg === -90 ? `${keyboardInsetPx}px` : undefined,
                  paddingRight:
                    keyboardInsetPx > 0 && cssRotDeg === 90 ? `${keyboardInsetPx}px` : undefined,
                  transition: useLandscapeOverlayIme
                    ? undefined
                    : "padding 0.18s cubic-bezier(0.22, 1, 0.36, 1)",
                }}
                onPointerDown={(e) => {
                  if (toolbarAutoHidden) setToolbarAutoHidden(false);
                  const targetEl = e.target as HTMLElement | null;
                  if (
                    !desktopLockedPointerActive &&
                    targetEl?.closest("button, input, textarea, select, .kr-kuku-floating-ctl")
                  ) {
                    return;
                  }
                  if (typeof document !== "undefined" && document.activeElement instanceof HTMLElement) {
                    const activeEl = document.activeElement;
                    const activeTag = activeEl.tagName.toLowerCase();
                    if (
                      activeTag !== "body" &&
                      activeTag !== "html" &&
                      activeTag !== "input" &&
                      activeTag !== "textarea" &&
                      activeTag !== "select" &&
                      !activeEl.isContentEditable
                    ) {
                      activeEl.blur();
                    }
                  }
                  if (handPanActive && desktopStageMetrics) {
                    e.preventDefault();
                    capturePointerSafe(e.currentTarget, e.pointerId);
                    handDragRef.current = {
                      active: true,
                      pointerId: e.pointerId,
                      startClientX: e.clientX,
                      startClientY: e.clientY,
                      startPanX: desktopStageMetrics.panOffset.x,
                      startPanY: desktopStageMetrics.panOffset.y,
                    };
                    setHandDragging(true);
                    return;
                  }
                  onCanvasPointer("down", e);
                }}
                onPointerMove={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (handDragRef.current.active && e.pointerId === handDragRef.current.pointerId) {
                    if (desktopStageMetrics && onChangeStagePanOffset) {
                      const rawDx = e.clientX - handDragRef.current.startClientX;
                      const rawDy = e.clientY - handDragRef.current.startClientY;
                      const dx =
                        cssRotDeg === 90 ? rawDy : cssRotDeg === -90 ? -rawDy : rawDx;
                      const dy =
                        cssRotDeg === 90 ? -rawDx : cssRotDeg === -90 ? rawDx : rawDy;
                      const clamped = clampStagePanOffset(
                        {
                          x: handDragRef.current.startPanX + dx,
                          y: handDragRef.current.startPanY + dy,
                        },
                        desktopStageMetrics.renderedCssWidth,
                        desktopStageMetrics.renderedCssHeight,
                        desktopStageMetrics.displayWidth,
                        desktopStageMetrics.displayHeight
                      );
                      onChangeStagePanOffset(clamped.panOffset);
                    }
                    return;
                  }
                  if (handPanActive) return;
                  if (!desktopLockedPointerActive && targetEl?.closest(".kr-kuku-floating-ctl")) {
                    return;
                  }
                  onCanvasPointer("move", e);
                }}
                onPointerUp={(e) => {
                  if (handDragRef.current.active && e.pointerId === handDragRef.current.pointerId) {
                    handDragRef.current.active = false;
                    setHandDragging(false);
                    return;
                  }
                  if (handPanActive) return;
                  const targetEl = e.target as HTMLElement | null;
                  if (!desktopLockedPointerActive && targetEl?.closest(".kr-kuku-floating-ctl")) {
                    return;
                  }
                  onCanvasPointer("up", e);
                }}
                onPointerCancel={(e) => {
                  if (handDragRef.current.active) {
                    handDragRef.current.active = false;
                    setHandDragging(false);
                    return;
                  }
                  if (handPanActive) return;
                  onCanvasPointer("up", e);
                }}
                onWheel={(e) => onCanvasWheel?.(e)}
                onContextMenu={(e) => {
                  e.preventDefault();
                }}
              >
                {/* Mobile Minimal Translucent Top HUD: Row 1 = Back Pill ONLY; Row 2 (shifted down) = Signal Button + Conditional Lag Warning Button */}
                {isMobile && (() => {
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
                  const speedBytesKB = liveSpeedKbps / 8;
                  const liveSpeedText =
                    speedBytesKB < 0.5
                      ? t("kuku.netIdleZeroSpeed")
                      : speedBytesKB >= 1024
                      ? `${(speedBytesKB / 1024).toFixed(2)} MB/s`
                      : `${Math.max(1, Math.round(speedBytesKB))} KB/s`;
                  const compactSpeedText =
                    speedBytesKB >= 1024
                      ? `${(speedBytesKB / 1024).toFixed(1)} MB/s`
                      : `${Math.max(1, Math.round(speedBytesKB))} KB/s`;
                  const transportText = formatStageConnectionMode(t, activeHost, udpFastActive);
                  const transportBadge = resolveStageTransportBadge(t, activeHost, udpFastActive);
                  const cleanLanAddr = isHostOnLan(activeHost)
                    ? formatCleanPeerAddr(activeHost.addr)
                    : "";
                  const cleanP2pAddr = isHostDirectWanP2p(activeHost)
                    ? formatCleanPeerAddr(activeHost.addr)
                    : "";

                  return (
                    <div className="kr-kuku-top-hud" style={{ alignItems: "flex-start" }}>
                      <div
                        className="kr-kuku-top-hud-group"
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
                              <span
                                style={{
                                  color: "#67e8f9",
                                  fontVariantNumeric: "tabular-nums",
                                  whiteSpace: "nowrap",
                                }}
                              >
                                {streamStats.fps}fps
                                {speedBytesKB >= 0.5 ? ` · ${compactSpeedText}` : ""}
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
                            title={transportBadge.tooltip}
                            className="kr-kuku-floating-ctl"
                            onClick={() => {
                              setLagPopupOpen(false);
                              setSignalPopupOpen((v) => !v);
                            }}
                            style={{
                              pointerEvents: "auto",
                              height: 28,
                              padding: "0 8px",
                              borderRadius: 7,
                              border: signalPopupOpen
                                ? "1px solid rgba(103, 232, 249, 0.55)"
                                : "1px solid rgba(255, 255, 255, 0.14)",
                              background: "rgba(24, 26, 34, 0.84)",
                              backdropFilter: "blur(10px)",
                              WebkitBackdropFilter: "blur(10px)",
                              display: "inline-flex",
                              alignItems: "center",
                              justifyContent: "center",
                              gap: 6,
                              cursor: "pointer",
                              flexShrink: 0,
                            }}
                          >
                            <span
                              style={{
                                display: "inline-flex",
                                alignItems: "flex-end",
                                gap: 2,
                                height: 14,
                              }}
                            >
                              <span
                                style={{
                                  width: 3,
                                  height: 6,
                                  borderRadius: 1.5,
                                  background: signalBars >= 1 ? signalColor : "rgba(255,255,255,0.22)",
                                }}
                              />
                              <span
                                style={{
                                  width: 3,
                                  height: 10,
                                  borderRadius: 1.5,
                                  background: signalBars >= 2 ? signalColor : "rgba(255,255,255,0.22)",
                                }}
                              />
                              <span
                                style={{
                                  width: 3,
                                  height: 14,
                                  borderRadius: 1.5,
                                  background: signalBars >= 3 ? signalColor : "rgba(255,255,255,0.22)",
                                }}
                              />
                            </span>
                            <span className={`kr-pro-transport-chip on-dark ${transportBadge.tone}`}>
                              {transportBadge.label}
                            </span>
                          </button>

                          {onToggleRotateScreen && (
                            <button
                              type="button"
                              title={t("kuku.rotateScreen")}
                              aria-label={t("kuku.rotateScreen")}
                              className="kr-kuku-floating-ctl"
                              onClick={onToggleRotateScreen}
                              style={{
                                pointerEvents: "auto",
                                width: 28,
                                height: 28,
                                padding: 0,
                                borderRadius: 7,
                                border: "1px solid rgba(255, 255, 255, 0.14)",
                                background: "rgba(24, 26, 34, 0.88)",
                                color: "rgba(244, 244, 245, 0.92)",
                                display: "inline-flex",
                                alignItems: "center",
                                justifyContent: "center",
                                cursor: "pointer",
                                flexShrink: 0,
                              }}
                            >
                              <svg
                                width="15"
                                height="15"
                                viewBox="0 0 24 24"
                                fill="none"
                                stroke="currentColor"
                                strokeWidth="1.9"
                                strokeLinecap="round"
                                strokeLinejoin="round"
                                aria-hidden="true"
                              >
                                <rect x="6" y="4" width="10" height="16" rx="2" />
                                <path d="M19 8.5a4.5 4.5 0 0 1 .5 6.5L17.5 17" />
                                <polyline points="17.5 13.8 17.5 17 20.7 17" />
                              </svg>
                            </button>
                          )}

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

                          {activeHost.targets.length > 1 && (
                            <button
                              type="button"
                              className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                              style={{
                                whiteSpace: "nowrap",
                                flexShrink: 0,
                                gap: 5,
                                borderColor: "rgba(56, 189, 248, 0.45)",
                                background: "rgba(15, 23, 42, 0.84)",
                              }}
                              onClick={() => {
                                const curIdx = activeHost.targets.findIndex(
                                  (tg) => tg.id === activeTarget.id
                                );
                                const nextTg =
                                  activeHost.targets[
                                    (curIdx >= 0 ? curIdx + 1 : 0) % activeHost.targets.length
                                  ];
                                if (nextTg) {
                                  onSelectTarget(activeHost, nextTg);
                                }
                              }}
                            >
                              <span style={{ color: "#38bdf8", fontWeight: 700 }}>
                                {t("stage.quickMonitorPill", {
                                  cur:
                                    Math.max(
                                      0,
                                      activeHost.targets.findIndex(
                                        (tg) => tg.id === activeTarget.id
                                      )
                                    ) + 1,
                                  total: activeHost.targets.length,
                                })}
                              </span>
                              <span style={{ opacity: 0.85 }}>⟳</span>
                            </button>
                          )}

                          {viewOnlyMode && onToggleViewOnlyMode && (
                            <button
                              type="button"
                              className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                              style={{
                                borderColor: "rgba(129, 140, 248, 0.55)",
                                background: "rgba(30, 27, 75, 0.86)",
                                whiteSpace: "nowrap",
                                flexShrink: 0,
                                gap: 8,
                              }}
                              onClick={onToggleViewOnlyMode}
                            >
                              <span style={{ whiteSpace: "nowrap" }}>{t("proHome.viewModeBarLabel")}</span>
                              <span style={{ color: "#67e8f9", whiteSpace: "nowrap" }}>
                                {t("proHome.viewModeResumeCtrl")}
                              </span>
                            </button>
                          )}
                        </div>

                        {/* Popover A: Signal Button Details (Live Latency RTT + FPS + Speed + Codec + Encryption + Copy All) */}
                        {signalPopupOpen && (
                          <div
                            className="kr-kuku-floating-ctl"
                            onPointerDown={(e) => e.stopPropagation()}
                            style={{
                              pointerEvents: "auto",
                              position: "absolute",
                              top: 68,
                              left: 0,
                              width: 268,
                              maxWidth: "calc(100vw - 36px)",
                              padding: "13px 15px 11px",
                              borderRadius: 14,
                              background: "rgba(22, 24, 34, 0.96)",
                              backdropFilter: "blur(16px)",
                              WebkitBackdropFilter: "blur(16px)",
                              border: "1px solid rgba(255, 255, 255, 0.14)",
                              boxShadow: "0 16px 38px rgba(0, 0, 0, 0.62)",
                              color: "#f4f4f5",
                              display: "flex",
                              flexDirection: "column",
                              gap: 7,
                              zIndex: 32,
                            }}
                          >
                            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                              <span style={{ fontSize: 13, fontWeight: 700, display: "inline-flex", alignItems: "center", gap: 6 }}>
                                <span style={{ width: 8, height: 8, borderRadius: 999, background: signalColor }} />
                                {t("proHome.telemTitle")}
                              </span>
                              <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                                <span className={`kr-pro-transport-chip on-dark ${transportBadge.tone}`}>
                                  {transportBadge.label}
                                </span>
                                <span style={{ fontSize: 11.5, color: "rgba(161, 161, 170, 0.9)", fontVariantNumeric: "tabular-nums" }}>
                                  {frameW}×{frameH}
                                </span>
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
                              <span>{t("proHome.telemCodec")}</span>
                              <span>{activeCodecLabel}</span>
                            </div>
                            <div style={{ fontSize: 11, color: "rgba(161, 161, 170, 0.92)", display: "flex", justifyContent: "space-between" }}>
                              <span>{t("proHome.telemEncryption")}</span>
                              <span>{t("proHome.telemEncryptionVal")}</span>
                            </div>
                            <div style={{ fontSize: 11, color: "rgba(161, 161, 170, 0.92)", display: "flex", justifyContent: "space-between", gap: 8 }}>
                              <span>{t("kuku.signalChannelLabel")}</span>
                              <span style={{ textAlign: "right" }}>{transportText}</span>
                            </div>
                            {cleanLanAddr && (
                              <div style={{ fontSize: 11, color: "rgba(161, 161, 170, 0.92)", display: "flex", justifyContent: "space-between", gap: 8, fontVariantNumeric: "tabular-nums" }}>
                                <span>{t("proHome.telemLanAddr")}</span>
                                <span>{cleanLanAddr}</span>
                              </div>
                            )}
                            {cleanP2pAddr && (
                              <div style={{ fontSize: 11, color: "rgba(161, 161, 170, 0.92)", display: "flex", justifyContent: "space-between", gap: 8, fontVariantNumeric: "tabular-nums" }}>
                                <span>{t("proHome.telemP2pAddr")}</span>
                                <span>{cleanP2pAddr}</span>
                              </div>
                            )}
                            <div style={{ display: "flex", justifyContent: "space-between", gap: 8, marginTop: 4 }}>
                              <button
                                type="button"
                                onClick={() => {
                                  const txt = [
                                    `${activeHost.host_name} (${frameW}x${frameH})`,
                                    `RTT: ${effRtt}ms | FPS: ${streamStats.fps}`,
                                    `Codec: ${activeCodecLabel} | Speed: ${liveSpeedText}`,
                                    `Channel: ${transportText}`,
                                    ...(cleanLanAddr ? [`LAN: ${cleanLanAddr}`] : []),
                                    ...(cleanP2pAddr ? [`P2P: ${cleanP2pAddr}`] : []),
                                  ].join("\n");
                                  void navigator.clipboard?.writeText(txt).catch(() => {});
                                  setSignalPopupOpen(false);
                                }}
                                style={{
                                  height: 30,
                                  padding: "0 12px",
                                  borderRadius: 999,
                                  border: "1px solid rgba(255,255,255,0.16)",
                                  background: "rgba(255, 255, 255, 0.08)",
                                  color: "#e4e4e7",
                                  fontSize: 11.5,
                                  fontWeight: 600,
                                  cursor: "pointer",
                                }}
                              >
                                {t("proHome.telemCopyAll")}
                              </button>
                              <button
                                type="button"
                                onClick={() => setSignalPopupOpen(false)}
                                style={{
                                  height: 30,
                                  padding: "0 18px",
                                  borderRadius: 999,
                                  border: "none",
                                  background: "var(--accent-btn-grad)",
                                  color: "#ffffff",
                                  fontSize: 12,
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

                      <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
                        {isDesktopTarget &&
                          (viewport.zoom > 1.02 ||
                            (!isMobileKeyboardOccluding &&
                              (Math.abs(viewport.panX) > 0.02 ||
                                Math.abs(viewport.panY) > 0.02))) &&
                          onResetViewport && (
                            <button
                              type="button"
                              className="kr-kuku-hud-pill kr-kuku-floating-ctl"
                              style={{ whiteSpace: "nowrap", flexShrink: 0 }}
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

                {/* Landscape Left-Edge Hold Trigger Pills (Right-Click Mode / Shift / Cmd or Ctrl) */}
                {isMobile &&
                  isDesktopTarget &&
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

                {/* Non-blocking warning if controlled Android phone has Accessibility touch disabled */}
                {activeTarget.capabilities.node_kind === "android_device" &&
                  activeTarget.capabilities.input.multitouch_slots === 0 &&
                  hasFirstFrame &&
                  !isStopped &&
                  !viewOnlyMode && (
                    <div
                      className="kr-kuku-floating-ctl"
                      onPointerDown={(e) => e.stopPropagation()}
                      style={{
                        position: "absolute",
                        top: isMobile ? 64 : 12,
                        left: "50%",
                        transform: "translateX(-50%)",
                        padding: "6px 13px",
                        borderRadius: 999,
                        background: "rgba(24, 18, 8, 0.88)",
                        border: "1px solid rgba(245, 158, 11, 0.55)",
                        color: "#fcd34d",
                        fontSize: 12,
                        fontWeight: 600,
                        zIndex: 22,
                        maxWidth: "calc(100% - 28px)",
                        textAlign: "center",
                        pointerEvents: "auto",
                        boxShadow: "0 8px 24px rgba(0, 0, 0, 0.42)",
                      }}
                    >
                      {t("stage.androidA11yMissingHint")}
                    </div>
                  )}

                <div
                  ref={stageBoxRef}
                  className="kr-stage-frame-box"
                  style={
                    desktopStageMetrics && displayFrameSize.width > 0
                      ? (() => {
                          const snappedLeft = desktopStageMetrics.isPixelated
                            ? Math.round(desktopStageMetrics.renderedLeft * liveDpr) / liveDpr
                            : desktopStageMetrics.renderedLeft;
                          const snappedTop = desktopStageMetrics.isPixelated
                            ? Math.round(desktopStageMetrics.renderedTop * liveDpr) / liveDpr
                            : desktopStageMetrics.renderedTop;
                          return {
                            position: "absolute" as const,
                            left: 0,
                            top: 0,
                            flexShrink: 0,
                            width: `${desktopStageMetrics.renderedCssWidth}px`,
                            height: `${desktopStageMetrics.renderedCssHeight}px`,
                            transform: `translate3d(${snappedLeft}px, ${snappedTop}px, 0)`,
                            background: hasFirstFrame && !isStopped ? "#000" : "var(--bg-surface)",
                          };
                        })()
                      : (() => {
                          if (activeFitBox) {
                            return {
                              width: `${activeFitBox.width}px`,
                              height: `${activeFitBox.height}px`,
                              maxWidth: "100%",
                              maxHeight: useLandscapeOverlayIme ? "none" : "100%",
                              flexShrink: 0,
                              overflow: isDesktopTarget ? ("visible" as const) : undefined,
                              background: hasFirstFrame && !isStopped ? "#000" : "var(--bg-surface)",
                              position: "relative" as const,
                            };
                          }
                          return {
                            width: "100%",
                            height: "100%",
                            maxWidth: "100%",
                            maxHeight: "100%",
                            flexShrink: 0,
                            overflow: isDesktopTarget ? ("visible" as const) : undefined,
                            background: hasFirstFrame && !isStopped ? "#000" : "var(--bg-surface)",
                            position: "relative" as const,
                          };
                        })()
                  }
                >
                  {(() => {
                    const liveVc = virtualCursorLiveRef?.current ?? virtualCursor;
                    const virtualCursorCssShape =
                      remoteCursorCss && remoteCursorCss !== "none" ? remoteCursorCss : "default";
                    const desktopCanvasCursor = handPanActive
                      ? handDragging
                        ? "grabbing"
                        : "grab"
                      : relativeMouseLocked
                      ? "none"
                      : !hostCursorHidden && remoteCursorCss === "none"
                      ? "none"
                      : remoteCursorCss && remoteCursorCss !== "none"
                      ? remoteCursorCss
                      : "default";
                    const isPix = isPixelatedNow;
                    const isCrispWebkit =
                      isIosClient() && !isPix && effectivePhysScale > 1.05;
                    const stageZoomCss = computeLayoutBoxZoomStyle(
                      !useDesktopViewportEngine && isDesktopTarget ? liveVp : DEFAULT_VIEWPORT
                    );
                    return (
                      <div
                        ref={stageTransformDomRef}
                        style={stageZoomCss}
                      >
                        <canvas
                          key={canvasKey}
                          ref={canvasRef}
                          data-fit-fill={
                            useDesktopViewportEngine && !fitWindowResolution ? "1" : "0"
                          }
                          data-pixelated={isPix ? "1" : "0"}
                          data-crisp-webkit={isCrispWebkit ? "1" : "0"}
                          style={{
                            width: "100%",
                            height: "100%",
                            display: "block",
                            objectFit:
                              useDesktopViewportEngine && !fitWindowResolution
                                ? "fill"
                                : "contain",
                            imageRendering: isPix
                              ? "pixelated"
                              : isCrispWebkit
                              ? undefined
                              : "auto",
                            background: "transparent",
                            touchAction: "none",
                            cursor: isDesktopTarget ? desktopCanvasCursor : "default",
                            opacity: hasFirstFrame && !isStopped ? (isHandoffHolding ? 0.96 : 1) : 0,
                            transition: "opacity 0.18s ease",
                          }}
                        />
                        {isDesktopTarget &&
                          hasFirstFrame &&
                          !isStopped &&
                          liveVc?.visible &&
                          (remoteCursorCss !== "none" || hostCursorHidden) && (
                            <div
                              ref={virtualCursorDomRef}
                              style={{
                                position: "absolute",
                                left: `${liveVc.x * 100}%`,
                                top: `${liveVc.y * 100}%`,
                                pointerEvents: "none",
                                zIndex: 6,
                                transform: "scale(1)",
                                transformOrigin: "0 0",
                              }}
                            >
                              {liveVc.dragging && (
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
                              <VirtualCursorGraphic cssCursor={virtualCursorCssShape} />
                            </div>
                          )}
                      </div>
                    );
                  })()}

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

                      {!isStopped && !isStarting && !streamStale && !isMobile && (
                        <div className="kr-pro-conn-steps">
                          <span className="done">✓ {t("proHome.connStep1")}</span>
                          <span className="done">✓ {t("proHome.connStep2")}</span>
                          <span className={activeHost.connected ? "done" : "active"}>
                            {activeHost.connected ? "✓" : "●"} {t("proHome.connStep3")}
                          </span>
                          <span className="active">● {t("proHome.connStep4")}</span>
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

                      {!isStopped && streamStale && !isHandoffHolding && (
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

                  {isHandoffHolding && handoffHold && (
                    <div
                      className="kr-kuku-floating-ctl"
                      style={{
                        position: "absolute",
                        top: isMobile ? 64 : 14,
                        left: "50%",
                        transform: "translateX(-50%)",
                        padding: "6px 14px",
                        borderRadius: 999,
                        background: "rgba(13, 18, 28, 0.86)",
                        backdropFilter: "blur(12px)",
                        WebkitBackdropFilter: "blur(12px)",
                        border: "1px solid rgba(99, 102, 241, 0.45)",
                        boxShadow: "0 8px 24px rgba(0, 0, 0, 0.42)",
                        color: "#e0e7ff",
                        fontSize: 12,
                        fontWeight: 600,
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        zIndex: 24,
                        pointerEvents: "none",
                        maxWidth: "calc(100% - 28px)",
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                    >
                      <svg width="14" height="14" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                        <circle
                          cx="12"
                          cy="12"
                          r="9"
                          stroke="rgba(165, 180, 252, 0.25)"
                          strokeWidth="2.6"
                        />
                        <path
                          d="M21 12a9 9 0 0 0-9-9"
                          stroke="#818cf8"
                          strokeWidth="2.6"
                          strokeLinecap="round"
                        >
                          <animateTransform
                            attributeName="transform"
                            type="rotate"
                            from="0 12 12"
                            to="360 12 12"
                            dur="0.8s"
                            repeatCount="indefinite"
                          />
                        </path>
                      </svg>
                      <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                        {t("stage.hostHandoffHoldPill", {
                          version: handoffHold.newVersion.replace(/^v/i, ""),
                        })}
                      </span>
                    </div>
                  )}

                  {!isHandoffHolding && hostUiHotPill && (
                    <div
                      className="kr-kuku-floating-ctl"
                      style={{
                        position: "absolute",
                        top: isMobile ? 64 : 14,
                        left: "50%",
                        transform: "translateX(-50%)",
                        padding: "5px 13px",
                        borderRadius: 999,
                        background: hostUiHotPill.done
                          ? "rgba(16, 42, 28, 0.88)"
                          : "rgba(13, 18, 28, 0.84)",
                        backdropFilter: "blur(12px)",
                        WebkitBackdropFilter: "blur(12px)",
                        border: hostUiHotPill.done
                          ? "1px solid rgba(74, 222, 128, 0.45)"
                          : "1px solid rgba(56, 189, 248, 0.42)",
                        color: hostUiHotPill.done ? "#86efac" : "#bae6fd",
                        fontSize: 11.5,
                        fontWeight: 600,
                        zIndex: 23,
                        pointerEvents: "none",
                        maxWidth: "calc(100% - 28px)",
                        whiteSpace: "nowrap",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                      }}
                    >
                      {hostUiHotPill.done
                        ? t("stage.hostUiHotDonePill", {
                            version: hostUiHotPill.version.replace(/^v/i, ""),
                          })
                        : t("stage.hostUiHotRunningPill", {
                            version: hostUiHotPill.version.replace(/^v/i, ""),
                          })}
                    </div>
                  )}

                  {!showPreFrameCard && streamStale && !isAutoReconnecting && !isHandoffHolding && (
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

                {/* Locked-Mouse 8% Edge Directional Glow Indicators */}
                {!isMobile &&
                  isDesktopTarget &&
                  (edgePushGlow.left > 0.02 ||
                    edgePushGlow.right > 0.02 ||
                    edgePushGlow.top > 0.02 ||
                    edgePushGlow.bottom > 0.02) && (
                    <div
                      style={{
                        position: "absolute",
                        inset: 0,
                        pointerEvents: "none",
                        zIndex: 20,
                      }}
                    >
                      {edgePushGlow.left > 0.02 && (
                        <div
                          style={{
                            position: "absolute",
                            left: 0,
                            top: 0,
                            bottom: 0,
                            width: 36,
                            background: `linear-gradient(90deg, rgba(99, 102, 241, ${(
                              0.42 * edgePushGlow.left
                            ).toFixed(2)}) 0%, transparent 100%)`,
                          }}
                        />
                      )}
                      {edgePushGlow.right > 0.02 && (
                        <div
                          style={{
                            position: "absolute",
                            right: 0,
                            top: 0,
                            bottom: 0,
                            width: 36,
                            background: `linear-gradient(270deg, rgba(99, 102, 241, ${(
                              0.42 * edgePushGlow.right
                            ).toFixed(2)}) 0%, transparent 100%)`,
                          }}
                        />
                      )}
                      {edgePushGlow.top > 0.02 && (
                        <div
                          style={{
                            position: "absolute",
                            top: 0,
                            left: 0,
                            right: 0,
                            height: 36,
                            background: `linear-gradient(180deg, rgba(99, 102, 241, ${(
                              0.42 * edgePushGlow.top
                            ).toFixed(2)}) 0%, transparent 100%)`,
                          }}
                        />
                      )}
                      {edgePushGlow.bottom > 0.02 && (
                        <div
                          style={{
                            position: "absolute",
                            bottom: 0,
                            left: 0,
                            right: 0,
                            height: 36,
                            background: `linear-gradient(0deg, rgba(99, 102, 241, ${(
                              0.42 * edgePushGlow.bottom
                            ).toFixed(2)}) 0%, transparent 100%)`,
                          }}
                        />
                      )}
                    </div>
                  )}

                {/* Centered Quick-Exit / Unlock HUD Toast (`Double-Tap Ctrl` / `Double-Tap Esc`) */}
                {stageHudToast && (
                  <div
                    style={{
                      position: "absolute",
                      top: "50%",
                      left: "50%",
                      transform: "translate(-50%, -50%)",
                      padding: "9px 18px",
                      borderRadius: 999,
                      background: "rgba(13, 17, 28, 0.9)",
                      backdropFilter: "blur(14px)",
                      WebkitBackdropFilter: "blur(14px)",
                      border: "1px solid rgba(129, 140, 248, 0.48)",
                      boxShadow: "0 12px 34px rgba(0, 0, 0, 0.58)",
                      color: "#f8fafc",
                      fontSize: 13,
                      fontWeight: 600,
                      letterSpacing: "0.01em",
                      pointerEvents: "none",
                      zIndex: 30,
                      whiteSpace: "nowrap",
                    }}
                  >
                    {stageHudToast}
                  </div>
                )}

                {/* Non-Occluding Stage File Drop Border & Top Pill */}
                {stageDragOver && activeHost?.connected && (
                  <div className="kr-stage-drop-overlay" aria-live="polite">
                    <div className="kr-stage-drop-card">
                      <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#67e8f9" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0 }}>
                        <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                        <polyline points="17 8 12 3 7 8" />
                        <line x1="12" y1="3" x2="12" y2="15" />
                      </svg>
                      <div>
                        <div className="kr-stage-drop-title">
                          {t("stage.dropFilesTitle", { host: activeHost.host_name })}
                        </div>
                        <div className="kr-stage-drop-sub">
                          {isDesktopTarget
                            ? t("stage.dropFilesDesktopSub")
                            : t("stage.dropFilesAndroidSub")}
                        </div>
                      </div>
                    </div>
                  </div>
                )}

                {/* Remote -> Local Mouse File Drag-Out Drop Dock */}
                {activeRemoteFileDrag && activeRemoteFileDrag.files.length > 0 && activeHost?.connected && (
                  <div
                    className={`kr-stage-remote-dragout-dock kr-kuku-floating-ctl ${
                      activeRemoteFileDrag.hovered ? "hovered" : ""
                    }`}
                    onPointerEnter={() => onRemoteDragDockHoverChange?.(true)}
                    onPointerLeave={() => onRemoteDragDockHoverChange?.(false)}
                    onPointerUp={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      onDropRemoteFilesToLocal?.();
                    }}
                  >
                    <svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="#67e8f9" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" style={{ flexShrink: 0 }}>
                      <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
                      <polyline points="7 10 12 15 17 10" />
                      <line x1="12" y1="15" x2="12" y2="3" />
                    </svg>
                    <div style={{ minWidth: 0 }}>
                      <div className="kr-stage-drop-title">
                        {t("stage.remoteDragOutZoneTitle")}
                      </div>
                      <div className="kr-stage-drop-sub" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {t("stage.remoteDragOutZoneSub", {
                          summary:
                            activeRemoteFileDrag.files.length === 1
                              ? activeRemoteFileDrag.files[0].name
                              : `${activeRemoteFileDrag.files[0].name} (+${activeRemoteFileDrag.files.length - 1})`,
                        })}
                      </div>
                    </div>
                  </div>
                )}

                {/* Non-Blocking Stage Transfer Progress Pill */}
                {stageTransferProgress && (
                  <div
                    className="kr-stage-transfer-pill kr-kuku-floating-ctl"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={() => {
                      if (
                        !stageTransferProgress.active &&
                        !(stageTransferProgress.stagedLocalPaths?.length)
                      ) {
                        onDismissTransferProgress?.();
                      }
                    }}
                  >
                    <div className="kr-stage-transfer-head">
                      <span>
                        {stageTransferProgress.error
                          ? stageTransferProgress.error
                          : stageTransferProgress.active
                          ? t(
                              stageTransferProgress.direction === "download"
                                ? "stage.receivingFilesProgress"
                                : "stage.sendingFilesProgress",
                              {
                                done: stageTransferProgress.doneCount,
                                total: stageTransferProgress.totalCount,
                                pct:
                                  stageTransferProgress.totalBytes > 0
                                    ? Math.min(
                                        100,
                                        Math.round(
                                          (stageTransferProgress.transferredBytes /
                                            stageTransferProgress.totalBytes) *
                                            100
                                        )
                                      )
                                    : Math.min(
                                        100,
                                        Math.round(
                                          (stageTransferProgress.doneCount /
                                            Math.max(1, stageTransferProgress.totalCount)) *
                                            100
                                        )
                                      ),
                              }
                            )
                          : t(
                              stageTransferProgress.direction === "download"
                                ? "stage.receivingFilesDone"
                                : "stage.sendingFilesDone",
                              {
                                total: stageTransferProgress.totalCount,
                              }
                            )}
                      </span>
                      {!stageTransferProgress.active && (
                        <button
                          type="button"
                          className="kr-stage-pill-close"
                          onClick={(e) => {
                            e.stopPropagation();
                            onDismissTransferProgress?.();
                          }}
                          aria-label={t("common.close")}
                        >
                          ×
                        </button>
                      )}
                    </div>
                    {stageTransferProgress.active && stageTransferProgress.activeFileName && (
                      <div className="kr-stage-transfer-sub">
                        {stageTransferProgress.activeFileName}
                      </div>
                    )}
                    {!stageTransferProgress.active &&
                      !stageTransferProgress.error &&
                      stageTransferProgress.stagedLocalPaths &&
                      stageTransferProgress.stagedLocalPaths.length > 0 && (
                        <div className="kr-stage-transfer-actions">
                          {onStartNativeFileDrag && (
                            <span
                              role="button"
                              tabIndex={0}
                              className="kr-stage-drag-chip"
                              onPointerDown={(e) => {
                                e.preventDefault();
                                e.stopPropagation();
                                onStartNativeFileDrag(stageTransferProgress.stagedLocalPaths!);
                              }}
                            >
                              ⇄ {t("stage.dragOutToLocalHandle")}
                            </span>
                          )}
                          {onRevealLocalPath && (
                            <button
                              type="button"
                              className="kr-btn"
                              style={{ height: 25, minHeight: 25, fontSize: 11, padding: "0 8px" }}
                              onClick={(e) => {
                                e.stopPropagation();
                                onRevealLocalPath(stageTransferProgress.stagedLocalPaths![0]);
                              }}
                            >
                              {t("stage.revealInFolderBtn")}
                            </button>
                          )}
                        </div>
                      )}
                  </div>
                )}

                {/* Android Dropped APK 2-Action Prompt */}
                {pendingApkDropPrompt && (
                  <div
                    className="kr-stage-apk-prompt kr-kuku-floating-ctl"
                    onPointerDown={(e) => e.stopPropagation()}
                  >
                    <div className="kr-stage-apk-title">
                      {t("stage.apkDropPromptTitle", {
                        count: pendingApkDropPrompt.files.length,
                        name: pendingApkDropPrompt.files[0]?.fileName ?? "app.apk",
                      })}
                    </div>
                    <div className="kr-stage-apk-actions">
                      <button
                        type="button"
                        className="kr-btn primary"
                        onClick={() => onResolveApkDropPrompt?.("install")}
                      >
                        {t("stage.apkInstallBtn")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn"
                        onClick={() => onResolveApkDropPrompt?.("share")}
                      >
                        {t("stage.apkSendShareBtn")}
                      </button>
                      <button
                        type="button"
                        className="kr-btn ghost"
                        onClick={() => onResolveApkDropPrompt?.("cancel")}
                      >
                        {t("common.cancel")}
                      </button>
                    </div>
                  </div>
                )}

                {/* Remote Clipboard Large / Manual File Banner */}
                {pendingRemoteClipboardBanner && (
                  <div
                    className="kr-stage-clipboard-banner kr-kuku-floating-ctl"
                    onPointerDown={(e) => e.stopPropagation()}
                  >
                    <span className="kr-stage-clipboard-text">
                      {t("stage.remoteClipboardBanner", {
                        count: pendingRemoteClipboardBanner.files.length,
                        sizeMb: (
                          pendingRemoteClipboardBanner.totalBytes /
                          (1024 * 1024)
                        ).toFixed(1),
                      })}
                    </span>
                    <button
                      type="button"
                      className="kr-btn primary"
                      style={{ height: 28, minHeight: 28, fontSize: 11.5, padding: "0 10px" }}
                      onClick={() => onConfirmSyncRemoteClipboard?.()}
                    >
                      {t("stage.remoteClipboardCopyBtn")}
                    </button>
                    <button
                      type="button"
                      className="kr-stage-pill-close"
                      aria-label={t("common.close")}
                      onClick={() => onDismissRemoteClipboardBanner?.()}
                    >
                      ×
                    </button>
                  </div>
                )}

                {/* Locked-Mouse Full-Viewport Hit Shield: prevents invisible OS-confined cursor from triggering floating overlays */}
                {desktopLockedPointerActive && !isAutoReconnecting && (
                  <div
                    aria-hidden="true"
                    style={{
                      position: "absolute",
                      inset: 0,
                      zIndex: 27,
                      cursor: "none",
                      background: "transparent",
                    }}
                  />
                )}

                {/* Bottom-Right 160px Real-Time Minimap (`StageMinimap`) */}
                {showMinimapOverlay && desktopStageMetrics && minimapCanvasRef && onChangeStagePanOffset && (
                  <StageMinimap
                    t={t}
                    metrics={desktopStageMetrics}
                    minimapCanvasRef={minimapCanvasRef}
                    onChangePanOffset={onChangeStagePanOffset}
                    onCloseMinimap={onToggleMinimap}
                  />
                )}

                {/* KuKu-Remote Screen-Touch Virtual Mouse (Fig. 2–8: Silent FAB -> Split-Wing Mouse -> 4-Way Wheel Cross) */}
                {isMobile &&
                  isDesktopTarget &&
                  hasFirstFrame &&
                  !isStopped &&
                  !viewOnlyMode &&
                  desktopTouchMode === "touch" &&
                  touchVirtualMouseEnabled &&
                  stageWrapRef &&
                  stageBoxRef && (
                    <TouchVirtualMouseOverlay
                      t={t}
                      visible={true}
                      isLandscapeStage={isLandscapeStage}
                      cssRotated90={cssRotated90}
                      pointerSpeed={pointerSpeed}
                      bottomObstaclePx={useLandscapeOverlayIme ? effectiveObstaclePx : 0}
                      stageWrapRef={stageWrapRef}
                      stageBoxRef={stageBoxRef}
                      viewportLiveRef={viewportLiveRef ?? localViewportFallbackRef}
                      onApplyEdgeViewportPan={onApplyMobileViewportPan}
                      onPointerEvent={(buttonsMask, normX, normY) => {
                        onVirtualMousePointer?.(buttonsMask, normX, normY);
                      }}
                      onWheelDelta2D={(dx, dy) => {
                        onFloatingWheelDelta?.(dy, dx);
                      }}
                      backInterceptorRef={touchVmouseBackRef}
                    />
                  )}

                {/* KuKu-Remote Translucent Floating Mouse Buttons & Vertical Wheel Strip (Trackpad Mode) */}
                {isMobile &&
                  isDesktopTarget &&
                  hasFirstFrame &&
                  !isStopped &&
                  !viewOnlyMode &&
                  desktopTouchMode === "trackpad" &&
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
                      capturePointerSafe(e.currentTarget, e.pointerId);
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
                      const spanW = Math.max(1, isCssRotated ? rect.height : rect.width);
                      const spanH = Math.max(1, isCssRotated ? rect.width : rect.height);
                      const effDx =
                        cssRotDeg === 90 ? rawDy : cssRotDeg === -90 ? -rawDy : rawDx;
                      const effDy =
                        cssRotDeg === 90 ? -rawDx : cssRotDeg === -90 ? rawDx : rawDy;
                      const maxYPct = isLandscapeStage ? 84 : 85;
                      const maxXPct = isLandscapeStage ? 78 : 92;
                      const nextXPct = Math.min(
                        maxXPct,
                        Math.max(8, g.startXPct + (effDx / spanW) * 100)
                      );
                      const nextYPct = Math.min(
                        maxYPct,
                        Math.max(10, g.startYPct + (effDy / spanH) * 100)
                      );
                      setMouseBtnLayout((prev) => ({
                        ...prev,
                        [orientKey]: {
                          ...prev[orientKey],
                          [which]: {
                            xPct: Math.round(nextXPct * 10) / 10,
                            yPct: Math.round(nextYPct * 10) / 10,
                          },
                        },
                      }));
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
                      if (wasRepositioning) {
                        setMouseBtnLayout((cur) => {
                          saveMouseBtnLayout(cur);
                          return cur;
                        });
                      } else {
                        onFloatingMouseButton?.(mask, false);
                      }
                    };

                    return (
                      <div ref={floatingLayerRef} className="kr-kuku-floating-layer">
                        <div
                          style={{
                            position: "absolute",
                            right: isLandscapeStage
                              ? "calc(96px + max(var(--kuku-safe-right, 0px), env(safe-area-inset-right, 0px)))"
                              : 12,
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
                              capturePointerSafe(e.currentTarget, e.pointerId);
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
                              capturePointerSafe(e.currentTarget, e.pointerId);
                              const coord =
                                cssRotDeg === 90
                                  ? -e.clientX
                                  : cssRotDeg === -90
                                  ? e.clientX
                                  : e.clientY;
                              wheelDragRef.current = {
                                active: true,
                                lastY: coord,
                                startY: coord,
                              };
                            }}
                            onPointerMove={(e) => {
                              e.stopPropagation();
                              if (!wheelDragRef.current.active) return;
                              const coord =
                                cssRotDeg === 90
                                  ? -e.clientX
                                  : cssRotDeg === -90
                                  ? e.clientX
                                  : e.clientY;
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

              </div>

              {/* KuKuVM-Style Right-Edge Vertical Action Dock Rail for Android Devices & VMs on Desktop */}
              {!isMobile && !isDesktopTarget && (
                <aside
                  className="kr-android-dock-rail kr-kuku-floating-ctl"
                  onPointerDown={(e) => e.stopPropagation()}
                >
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={`${t("stage.navBack")} (Esc)`}
                    onClick={() => onSendNav("back")}
                  >
                    <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                      <polyline points="15 18 9 12 15 6" />
                    </svg>
                    <span>{t("stage.navBack")}</span>
                  </button>
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.navHome")}
                    onClick={() => onSendNav("home")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <circle cx="12" cy="12" r="8" />
                    </svg>
                    <span>{t("stage.navHome")}</span>
                  </button>
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.navRecents")}
                    onClick={() => onSendNav("recents")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <rect x="5" y="5" width="14" height="14" rx="2.5" />
                    </svg>
                    <span>{t("stage.navRecents")}</span>
                  </button>

                  {activeTarget.capabilities.node_kind === "android_device" && onSendKeyCombo && (
                    <button
                      type="button"
                      className="kr-android-rail-btn"
                      disabled={!isTargetRunning || viewOnlyMode}
                      title={t("stage.navNotifications")}
                      onClick={() => onSendKeyCombo("notifications")}
                    >
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M18 8a6 6 0 0 0-12 0c0 7-3 9-3 9h18s-3-2-3-9" />
                        <path d="M13.73 21a2 2 0 0 1-3.46 0" />
                      </svg>
                      <span>{t("stage.navNotifications")}</span>
                    </button>
                  )}

                  {activeTarget.capabilities.android?.supports_vm_lifecycle && (
                    <button
                      type="button"
                      className="kr-android-rail-btn"
                      disabled={!isTargetRunning || viewOnlyMode}
                      title={t("stage.railRotate")}
                      onClick={() => onSendNav("rotate")}
                    >
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M21 12a9 9 0 1 1-3-6.7" />
                        <polyline points="21 3 21 9 15 9" />
                      </svg>
                      <span>{t("stage.railRotate")}</span>
                    </button>
                  )}

                  <div className="kr-android-rail-divider" />

                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.navVolUp")}
                    onClick={() => onSendNav("vol_up")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                      <line x1="19" y1="9" x2="19" y2="15" />
                      <line x1="16" y1="12" x2="22" y2="12" />
                    </svg>
                    <span>{t("stage.railVolUp")}</span>
                  </button>
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.navVolDown")}
                    onClick={() => onSendNav("vol_down")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" />
                      <line x1="16" y1="12" x2="22" y2="12" />
                    </svg>
                    <span>{t("stage.railVolDown")}</span>
                  </button>
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.proWakeScreen")}
                    onClick={() => onSendNav("wake")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <circle cx="12" cy="12" r="4" />
                      <line x1="12" y1="2" x2="12" y2="4" />
                      <line x1="12" y1="20" x2="12" y2="22" />
                      <line x1="4.93" y1="4.93" x2="6.34" y2="6.34" />
                      <line x1="17.66" y1="17.66" x2="19.07" y2="19.07" />
                      <line x1="2" y1="12" x2="4" y2="12" />
                      <line x1="20" y1="12" x2="22" y2="12" />
                    </svg>
                    <span>{t("stage.railWake")}</span>
                  </button>
                  <button
                    type="button"
                    className="kr-android-rail-btn"
                    disabled={!isTargetRunning || viewOnlyMode}
                    title={t("stage.railLock")}
                    onClick={() => onSendNav("lock")}
                  >
                    <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                      <rect x="4" y="11" width="16" height="10" rx="2" />
                      <path d="M8 11V7a4 4 0 0 1 8 0v4" />
                    </svg>
                    <span>{t("stage.railLock")}</span>
                  </button>

                  <div className="kr-android-rail-divider" />

                  {onToggleKeymapMaster && (
                    <button
                      type="button"
                      className={`kr-android-rail-btn ${activeKeymap ? "active" : ""}`}
                      disabled={!isTargetRunning || viewOnlyMode}
                      title={t("stage.railKeymap")}
                      onClick={onToggleKeymapMaster}
                    >
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <rect x="2" y="5" width="20" height="14" rx="2" />
                        <line x1="6" y1="9" x2="6.01" y2="9" />
                        <line x1="10" y1="9" x2="10.01" y2="9" />
                        <line x1="14" y1="9" x2="14.01" y2="9" />
                        <line x1="18" y1="9" x2="18.01" y2="9" />
                        <line x1="8" y1="15" x2="16" y2="15" />
                      </svg>
                      <span>{t("stage.railKeymap")}</span>
                    </button>
                  )}

                  {onOpenFileTransfer && (
                    <button
                      type="button"
                      className="kr-android-rail-btn"
                      title={t("stage.proFileTransferBtn")}
                      onClick={onOpenFileTransfer}
                    >
                      <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                        <path d="M3 7a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
                      </svg>
                      <span>{t("stage.railFiles")}</span>
                    </button>
                  )}
                </aside>
              )}
              </div>

              {isMobile && (
                <>
                  {/* Translucent KuKu Direct IME + 2-Page Swipable PC Keyboard Dock */}
                  <MobileKeyboardDock
                    t={t}
                    open={mobileKeyboardOpen}
                    isMacTarget={isMacTarget}
                    cssRotated90={cssRotated90}
                    isLandscape={isLandscapeStage}
                    imeShortcutBarMode={stagePrefs.mobileImeShortcutBarMode}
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

                  {/* KuKu-Remote Frosted-Glass Bar (Bottom in Portrait, Collapsible Right Rail in Landscape) */}
                  {!mobileKeyboardOpen && (
                    <>
                      <div
                        data-btn-count={isDesktopTarget ? 4 : 5}
                        className={`kr-kuku-bottom-bar kr-kuku-floating-ctl ${
                          toolbarAutoHidden || (isLandscapeStage && railCollapsed) ? "auto-hidden" : ""
                        }`}
                      >
                        {isLandscapeStage && (
                          <button
                            type="button"
                            className="kr-kuku-rail-toggle"
                            aria-label={t("stage.collapseRailAria")}
                            onClick={() => setRailCollapsed(true)}
                          >
                            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                              <polyline points="9 18 15 12 9 6" />
                            </svg>
                          </button>
                        )}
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

                            <button
                              type="button"
                              className="kr-kuku-bar-btn"
                              onClick={() => onSendNav("recents")}
                            >
                              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                                <rect x="5" y="5" width="14" height="14" rx="2.5" />
                              </svg>
                              <span>{t("stage.navRecents")}</span>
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

                      {isLandscapeStage && (toolbarAutoHidden || railCollapsed) && (
                        <button
                          type="button"
                          className="kr-kuku-rail-reveal-tab kr-kuku-floating-ctl"
                          aria-label={t("stage.expandRailAria")}
                          onClick={() => {
                            setRailCollapsed(false);
                            setToolbarAutoHidden(false);
                          }}
                        >
                          <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
                            <polyline points="15 18 9 12 15 6" />
                          </svg>
                        </button>
                      )}
                    </>
                  )}

                  {/* Complete KuKu-Remote Frosted Control Center */}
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
                    onRefreshHosts={onRefreshHosts}
                    onShowToast={onShowToast}
                    streamStats={streamStats}
                    sessionTrafficBytes={sessionTrafficBytes}
                    liveRttMs={liveRttMs}
                    udpFastActive={udpFastActive}
                    activeCodecLabel={activeCodecLabel}
                    liveSpeedKbps={liveSpeedKbps}
                    autoEquilibriumTier={autoEquilibriumTier}
                    pipelineDiag={pipelineDiag}
                    targetFps={targetFps}
                    fpsAuto={fpsAuto}
                    onChangeTargetFps={(fps) => onChangeTargetFps?.(fps)}
                    qualityPreset={qualityPreset}
                    customBitrateMbps={customBitrateMbps}
                    onApplyStreamQuality={(preset, mbps) => {
                      if (onApplyStreamQuality) {
                        onApplyStreamQuality(preset, mbps);
                      } else {
                        onChangeQualityPreset?.(preset);
                      }
                    }}
                    mobileNative1To1Zoom={clampedMobile1To1Zoom}
                    isMobileNative1To1={isMobileNative1To1}
                    onToggleMobileNative1To1={handleToggleMobileNative1To1}
                    mobileMatchedScreenLabel={mobileMatchedScreenLabel}
                    onMatchMobileScreenResolution={
                      isDesktopTarget ? handleMatchMobileScreenResolution : undefined
                    }
                    desktopTouchMode={desktopTouchMode}
                    onChangeDesktopTouchMode={(m) => onChangeDesktopTouchMode?.(m)}
                    floatingMouseVisible={floatingMouseVisible}
                    onToggleFloatingMouse={() => setFloatingMouseVisible((v) => !v)}
                    touchVirtualMouseEnabled={touchVirtualMouseEnabled}
                    onToggleTouchVirtualMouse={() => {
                      setTouchVirtualMouseEnabled((prev) => {
                        const next = !prev;
                        saveTouchVirtualMouseEnabled(next);
                        if (!next) {
                          const curVp = viewportLiveRef?.current ?? viewport;
                          if (
                            curVp.zoom <= 1.005 &&
                            (Math.abs(curVp.panX) > 0.001 || Math.abs(curVp.panY) > 0.001)
                          ) {
                            onApplyMobileViewportPan?.(resetZoom1EdgePan(curVp), true);
                          }
                        }
                        return next;
                      });
                    }}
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
                    remoteAudioEnabled={remoteAudioEnabled}
                    onToggleRemoteAudio={() => onToggleRemoteAudio?.()}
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
                    onPasteLocalBundleToRemote={onPasteLocalBundleToRemote}
                    hostCursorHidden={hostCursorHidden}
                    onToggleHostCursorHidden={onToggleHostCursorHidden}
                    hiDpiOverride={activeHiDpiOverride}
                    onChangeHiDpiOverride={handleChangeHiDpiOverride}
                    savedDisplayResPolicy={activeSavedResPolicy}
                    displayModesRefreshNonce={displayModesRefreshNonce}
                    onRequestDisplayResolution={handleRequestDisplayResolution}
                    onClearDisplayResolutionPolicy={handleClearDisplayResolutionPolicy}
                    onTrackVirtualDisplay={onTrackVirtualDisplay}
                    onUntrackVirtualDisplay={onUntrackVirtualDisplay}
                    onSendKeyCombo={onSendKeyCombo}
                    onSendNav={onSendNav}
                    onResetViewport={onResetViewport}
                    onToggleFullscreen={toggleFullscreen}
                    onEnterMiniWindow={() => onEnterMiniWindow?.()}
                    onOpenFileTransfer={() => onOpenFileTransfer?.()}
                    onOpenGestureGuide={() => setGestureGuideOpen(true)}
                    onExitKeepBackground={onBackToDevices}
                    onDisconnectSession={() => onDisconnectSession?.()}
                    remoteHostUpdateStatus={remoteHostUpdateStatus}
                    onUpdateRemoteHostUpdateStatus={onUpdateRemoteHostUpdateStatus}
                  />

                  {/* 3-Step Interactive Control Guide */}
                  <MobileGestureGuide
                    t={t}
                    open={gestureGuideOpen}
                    onClose={() => setGestureGuideOpen(false)}
                  />
                </>
              )}
            </>
          );
        })()
      ) : pendingConnect ? (
        <div
          style={{
            flex: 1,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            position: "relative",
            padding: 28,
            background: "var(--bg-stage, #070b14)",
          }}
        >
          <button
            type="button"
            className="kr-btn kr-kuku-floating-ctl"
            style={{
              position: "absolute",
              top: "calc(12px + max(var(--kuku-safe-top, 0px), env(safe-area-inset-top, 0px)))",
              left: "calc(14px + env(safe-area-inset-left, 0px))",
              height: 36,
              padding: "0 14px",
              borderRadius: 999,
              fontSize: 13,
              fontWeight: 600,
              zIndex: 10,
            }}
            onClick={() => (onCancelPendingConnect ?? onBackToDevices)()}
          >
            ‹ {t("stage.backToDevicesShort")}
          </button>
          <div className="kr-stage-placeholder" style={{ position: "relative", inset: "auto" }}>
            <KukuLogo size={54} />
            <div style={{ display: "flex", flexDirection: "column", gap: 4, alignItems: "center" }}>
              <div style={{ fontSize: 17, fontWeight: 700, color: "var(--text-strong)" }}>
                {pendingConnect.label}
              </div>
              {pendingConnect.subtitle && (
                <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                  {pendingConnect.subtitle}
                </div>
              )}
            </div>
            <div className="kr-stage-progress-track" role="progressbar" aria-label="connecting">
              <div className="kr-stage-progress-fill" />
            </div>
            <div className="kr-pro-conn-steps">
              <span className="done">✓ {t("proHome.connStep1")}</span>
              <span className="active">● {t("proHome.connStep2")}</span>
              <span>○ {t("proHome.connStep3")}</span>
              <span>○ {t("proHome.connStep4")}</span>
            </div>
            <div
              style={{
                fontSize: 12.5,
                fontWeight: 500,
                color: "var(--accent-text)",
                maxWidth: 320,
                lineHeight: 1.5,
                textAlign: "center",
              }}
            >
              {t("stage.fastConnectingHint")}
            </div>
            <button
              type="button"
              className="kr-btn"
              style={{ marginTop: 4, minWidth: 120, borderRadius: 999 }}
              onClick={() => (onCancelPendingConnect ?? onBackToDevices)()}
            >
              {t("stage.cancelConnectBtn")}
            </button>
          </div>
        </div>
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
      <DisplayResolutionScopeModal
        t={t}
        open={pendingResScopeSpec != null}
        spec={pendingResScopeSpec}
        currentSavedPolicy={activeSavedResPolicy}
        busy={applyingResScope}
        onSelectScope={(scope) => {
          if (pendingResScopeSpec) {
            void executeDisplayResolutionWithScope(pendingResScopeSpec, scope);
          }
        }}
        onCancel={() => {
          if (!applyingResScope) {
            setPendingResScopeSpec(null);
          }
        }}
      />
      <StageCanvasRecorderOverlay
        t={t}
        canvasRef={canvasRef}
        hasFirstFrame={hasFirstFrame}
        targetName={activeTarget?.name || activeHost?.host_name || "KuKu"}
        onShowToast={onShowToast}
      />
    </main>
  );
}

function StageCanvasRecorderOverlay({
  t,
  canvasRef,
  hasFirstFrame,
  targetName,
  onShowToast,
}: {
  t: (key: string, params?: Record<string, string | number>) => string;
  canvasRef: RefObject<HTMLCanvasElement | null>;
  hasFirstFrame: boolean;
  targetName: string;
  onShowToast?: (msg: string) => void;
}) {
  const [recording, setRecording] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const pendingAutoStartRef = useRef(false);

  const stopAndSaveRecording = () => {
    const rec = recorderRef.current;
    if (rec && rec.state !== "inactive") {
      rec.stop();
    }
    recorderRef.current = null;
    setRecording(false);
  };

  const startRecordingNow = () => {
    const canvas = canvasRef.current;
    if (!canvas || typeof MediaRecorder === "undefined" || typeof canvas.captureStream !== "function") {
      onShowToast?.(t("bento.recordUnsupportedToast"));
      return;
    }
    if (recorderRef.current && recorderRef.current.state !== "inactive") return;
    try {
      const stream = canvas.captureStream(30);
      const mimeCandidates = [
        "video/webm;codecs=vp9",
        "video/webm;codecs=vp8",
        "video/webm",
        "video/mp4",
      ];
      const chosenMime =
        mimeCandidates.find((m) =>
          typeof MediaRecorder.isTypeSupported === "function"
            ? MediaRecorder.isTypeSupported(m)
            : false
        ) || "";
      const recorder = chosenMime
        ? new MediaRecorder(stream, { mimeType: chosenMime })
        : new MediaRecorder(stream);
      chunksRef.current = [];
      recorder.ondataavailable = (ev) => {
        if (ev.data && ev.data.size > 0) {
          chunksRef.current.push(ev.data);
        }
      };
      recorder.onstop = () => {
        const mime = recorder.mimeType || chosenMime || "video/webm";
        const ext = mime.includes("mp4") ? "mp4" : "webm";
        const blob = new Blob(chunksRef.current, { type: mime });
        chunksRef.current = [];
        if (blob.size > 0 && typeof document !== "undefined") {
          const url = URL.createObjectURL(blob);
          const safe = targetName.replace(/[^a-zA-Z0-9\u4e00-\u9fa5_-]+/g, "_");
          const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
          const a = document.createElement("a");
          a.href = url;
          a.download = `KuKu_Record_${safe}_${stamp}.${ext}`;
          a.style.display = "none";
          document.body.appendChild(a);
          a.click();
          window.setTimeout(() => {
            a.remove();
            URL.revokeObjectURL(url);
          }, 2000);
          onShowToast?.(t("bento.recordSavedToast"));
        }
      };
      recorder.start(1000);
      recorderRef.current = recorder;
      setElapsedSec(0);
      setRecording(true);
      onShowToast?.(t("bento.recordStartedToast"));
    } catch (e) {
      onShowToast?.(String(e));
    }
  };

  useEffect(() => {
    if (typeof window === "undefined") return;
    try {
      const raw = window.localStorage.getItem("kuku-remote-next-record");
      if (raw) {
        const ts = Number(raw);
        window.localStorage.removeItem("kuku-remote-next-record");
        if (Number.isFinite(ts) && Date.now() - ts < 15_000) {
          pendingAutoStartRef.current = true;
        }
      }
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    if (pendingAutoStartRef.current && hasFirstFrame) {
      pendingAutoStartRef.current = false;
      startRecordingNow();
    }
  });

  useEffect(() => {
    if (!recording) return;
    const id = window.setInterval(() => setElapsedSec((s) => s + 1), 1000);
    return () => window.clearInterval(id);
  }, [recording]);

  useEffect(() => {
    return () => {
      if (recorderRef.current && recorderRef.current.state !== "inactive") {
        recorderRef.current.stop();
      }
    };
  }, []);

  if (!recording) return null;

  const mm = String(Math.floor(elapsedSec / 60)).padStart(2, "0");
  const ss = String(elapsedSec % 60).padStart(2, "0");

  return (
    <div
      style={{
        position: "fixed",
        top: 52,
        right: 16,
        zIndex: 90,
        display: "inline-flex",
        alignItems: "center",
        gap: 8,
        padding: "5px 10px",
        borderRadius: 999,
        background: "rgba(15, 23, 42, 0.86)",
        border: "1px solid rgba(239, 68, 68, 0.55)",
        color: "#ffffff",
        fontSize: 12,
        fontWeight: 600,
        backdropFilter: "blur(8px)",
        boxShadow: "0 4px 14px rgba(0, 0, 0, 0.35)",
      }}
    >
      <span
        style={{
          width: 8,
          height: 8,
          borderRadius: 999,
          background: "#ef4444",
          display: "inline-block",
        }}
      />
      <span style={{ fontVariantNumeric: "tabular-nums" }}>
        REC {mm}:{ss}
      </span>
      <button
        type="button"
        onClick={stopAndSaveRecording}
        style={{
          border: "none",
          borderRadius: 999,
          background: "#ef4444",
          color: "#ffffff",
          fontSize: 11,
          fontWeight: 700,
          padding: "2px 9px",
          cursor: "pointer",
        }}
      >
        {t("bento.recordStopSaveBtn")}
      </button>
    </div>
  );
}
