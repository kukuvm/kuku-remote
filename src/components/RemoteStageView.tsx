import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type RefObject } from "react";
import type {
  AccountSessionView,
  ConnectedHostView,
  KeymapProfile,
  RemoteTargetSummary,
  StreamQualityPreset,
} from "../types/remote";
import type { DesktopTouchMode, ViewportTransform } from "../utils/uuDesktopInput";
import { KukuLogo, OfflineScreenArt } from "./Icons";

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
  keyboardInsetPx: number;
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
  smartMacWinMap?: boolean;
  onToggleSmartMacWinMap?: () => void;
  stickyModifiers?: number;
  onToggleStickyModifier?: (bit: number) => void;
  onTapVirtualHidKey?: (usage: number) => void;
  onSelectTarget: (host: ConnectedHostView, target: RemoteTargetSummary) => void;
  onRemoveFromWall: (hostId: string, targetId: string) => void;
  onStartTarget: (hostId: string, targetId: string) => void;
  onStopTarget?: (hostId: string, targetId: string) => void;
  onReconnect: () => void;
  onSendNav: (
    nav: "back" | "home" | "recents" | "vol_up" | "vol_down" | "rotate" | "wake" | "lock"
  ) => void;
  onSendText: () => void;
  onPushClipboard: () => void;
  onPullClipboard: () => void;
  onBackToDevices: () => void;
  onOpenAuthModal: () => void;
}

function UuMouseIcon({ highlight }: { highlight: "left" | "right" | "middle" }) {
  return (
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <rect x="5.5" y="2.5" width="13" height="19" rx="6.5" fill="rgba(212,212,216,0.82)" />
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

function VirtualCursorGraphic({ cssCursor }: { cssCursor: string }) {
  if (cssCursor === "text") {
    return (
      <svg
        width="20"
        height="24"
        viewBox="0 0 20 24"
        style={{ transform: "translate(-10px, -12px)", filter: "drop-shadow(0 1px 2px rgba(0,0,0,0.9))" }}
      >
        <path
          d="M6 3 H14 M10 3 V21 M6 21 H14"
          stroke="#ffffff"
          strokeWidth="2.2"
          strokeLinecap="round"
        />
        <path
          d="M6 3 H14 M10 3 V21 M6 21 H14"
          stroke="#111827"
          strokeWidth="0.9"
          strokeLinecap="round"
        />
      </svg>
    );
  }
  if (cssCursor === "pointer") {
    return (
      <svg
        width="23"
        height="23"
        viewBox="0 0 24 24"
        style={{ transform: "translate(-6px, -2px)", filter: "drop-shadow(0 1px 2px rgba(0,0,0,0.88))" }}
      >
        <path
          d="M9 2.5a1.5 1.5 0 0 1 1.5 1.5v5.2h1.2a1.4 1.4 0 0 1 1.4 1.2h1.1a1.4 1.4 0 0 1 1.4 1.3h1a1.4 1.4 0 0 1 1.4 1.4v3.4c0 2.8-2.2 5-5 5h-2.2c-2.1 0-3.9-1.2-4.7-3.1l-1.9-4.3a1.4 1.4 0 0 1 2.5-1.2l.8 1.6V4A1.5 1.5 0 0 1 9 2.5Z"
          fill="#ffffff"
          stroke="#111827"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg
      width="22"
      height="22"
      viewBox="0 0 24 24"
      style={{ filter: "drop-shadow(0 1px 2.5px rgba(0,0,0,0.9))" }}
    >
      <path
        d="M3 2 L3 19 L8 14.5 L11.5 21 L14 19.7 L10.6 13.3 L17.2 13.3 Z"
        fill="#ffffff"
        stroke="#111827"
        strokeWidth="1.6"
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
    keyboardInsetPx,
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
    smartMacWinMap = true,
    onToggleSmartMacWinMap,
    stickyModifiers = 0,
    onToggleStickyModifier,
    onTapVirtualHidKey,
    onSelectTarget,
    onRemoveFromWall,
    onStartTarget,
    onStopTarget,
    onReconnect,
    onSendNav,
    onSendText,
    onPushClipboard,
    onPullClipboard,
    onBackToDevices,
  } = props;

  const [toolbarCollapsed, setToolbarCollapsed] = useState(false);
  const [keybarOpen, setKeybarOpen] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);

  // Mobile UU-style states
  const [mobileKeyboardOpen, setMobileKeyboardOpen] = useState(false);
  const [mobileActionsOpen, setMobileActionsOpen] = useState(false);
  const [floatingMouseVisible, setFloatingMouseVisible] = useState(true);
  const [leftBtnHeld, setLeftBtnHeld] = useState(false);
  const [rightBtnHeld, setRightBtnHeld] = useState(false);
  const [midBtnHeld, setMidBtnHeld] = useState(false);
  const [wheelThumbOffsetPx, setWheelThumbOffsetPx] = useState(0);
  const mobileInputRef = useRef<HTMLInputElement | null>(null);
  const wheelDragRef = useRef<{ active: boolean; lastY: number; startY: number }>({
    active: false,
    lastY: 0,
    startY: 0,
  });

  useEffect(() => {
    if (mobileKeyboardOpen) {
      const id = window.setTimeout(() => mobileInputRef.current?.focus(), 40);
      return () => window.clearTimeout(id);
    }
  }, [mobileKeyboardOpen]);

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
      className="kr-stage-main"
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        background: "var(--bg-stage-grad)",
        display: "flex",
        flexDirection: "column",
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
              {isTargetRunning && onChangeQualityPreset && (
                <select
                  aria-label="quality"
                  className="kr-input"
                  value={qualityPreset}
                  onChange={(e) => onChangeQualityPreset(e.target.value as StreamQualityPreset)}
                  style={{ height: 26, minHeight: 26, padding: "0 8px", fontSize: 11.5, width: "auto" }}
                >
                  <option value="auto">{t("stage.qualityAuto")}</option>
                  <option value="ultra">{t("stage.qualityUltra")}</option>
                  <option value="balanced">{t("stage.qualityBalanced")}</option>
                  <option value="smooth">{t("stage.qualitySmooth")}</option>
                </select>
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
          const showPreFrameCard = isStopped || !hasFirstFrame;

          return (
            <>
              {/* Full-Screen Viewport Surface: acts as a full-bleed trackpad & pinch-zoom area on mobile */}
              <div
                ref={stageWrapRef}
                className="kr-stage-viewport-wrap"
                style={{ position: "relative" }}
                onPointerDown={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest("button, input, select, .kr-uu-floating-ctl")) return;
                  onCanvasPointer("down", e);
                }}
                onPointerMove={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest(".kr-uu-floating-ctl")) return;
                  onCanvasPointer("move", e);
                }}
                onPointerUp={(e) => {
                  const targetEl = e.target as HTMLElement | null;
                  if (targetEl?.closest(".kr-uu-floating-ctl")) return;
                  onCanvasPointer("up", e);
                }}
                onPointerCancel={(e) => onCanvasPointer("up", e)}
                onWheel={(e) => onCanvasWheel?.(e)}
                onContextMenu={(e) => {
                  if (isDesktopTarget) e.preventDefault();
                }}
              >
                {/* Mobile Minimal Top HUD (Zoom Reset + Subtle Back/Status Pill) */}
                <div className="kr-uu-top-hud">
                  <button
                    type="button"
                    className="kr-uu-hud-pill kr-uu-floating-ctl"
                    onClick={onBackToDevices}
                  >
                    <span style={{ fontSize: 13, lineHeight: 1 }}>‹</span>
                    <span
                      style={{
                        maxWidth: 120,
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {activeHost.host_name}
                    </span>
                    <span
                      style={{
                        width: 6,
                        height: 6,
                        borderRadius: 999,
                        background: activeHost.connected ? "#22d3ee" : "#f59e0b",
                      }}
                    />
                    {streamStats.fps > 0 && (
                      <span style={{ color: "#67e8f9", fontVariantNumeric: "tabular-nums" }}>
                        {streamStats.fps}fps
                      </span>
                    )}
                  </button>

                  {isDesktopTarget && viewport.zoom > 1.02 && onResetViewport && (
                    <button
                      type="button"
                      className="kr-uu-hud-pill kr-uu-floating-ctl"
                      onClick={onResetViewport}
                    >
                      <span>{Math.round(viewport.zoom * 100)}%</span>
                      <span style={{ color: "#22d3ee" }}>↺</span>
                    </button>
                  )}
                </div>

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
                        isDesktopTarget && viewport.zoom > 1.005
                          ? `scale(${viewport.zoom}) translate3d(${viewport.panX * 100}%, ${viewport.panY * 100}%, 0)`
                          : undefined,
                      willChange: isDesktopTarget && viewport.zoom > 1.005 ? "transform" : undefined,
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
                                left: -12,
                                top: -12,
                                width: 24,
                                height: 24,
                                borderRadius: 999,
                                border: "2px solid #3b82f6",
                                background: "rgba(59, 130, 246, 0.24)",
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
                          className="kr-btn primary kr-uu-floating-ctl"
                          onClick={() => onStartTarget(activeHost.host_id, activeTarget.id)}
                        >
                          {t("stage.startNowBtn")}
                        </button>
                      )}

                      {!isStopped && streamStale && (
                        <button
                          type="button"
                          className="kr-btn primary kr-uu-floating-ctl"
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

                  {!showPreFrameCard && streamStale && (
                    <div
                      className="kr-uu-floating-ctl"
                      style={{
                        position: "absolute",
                        top: 40,
                        left: "50%",
                        transform: "translateX(-50%)",
                        padding: "5px 12px",
                        borderRadius: 999,
                        background: "rgba(9, 13, 22, 0.9)",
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
                              background: "rgba(37, 99, 235, 0.3)",
                              border: "1px solid rgba(96, 165, 250, 0.75)",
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

                {/* UU-Remote Translucent Floating Mouse Buttons & Vertical Wheel Strip (Mobile Desktop Mode) */}
                {isDesktopTarget &&
                  hasFirstFrame &&
                  !isStopped &&
                  floatingMouseVisible &&
                  !mobileKeyboardOpen && (
                    <div className="kr-uu-floating-layer">
                      {/* Right-Edge Middle Mouse Button + Vertical Touch Scroll Strip */}
                      <div
                        style={{
                          position: "absolute",
                          right: 12,
                          bottom: 84,
                          display: "flex",
                          alignItems: "center",
                          gap: 10,
                        }}
                      >
                        <button
                          type="button"
                          aria-label="Middle Click"
                          className={`kr-uu-mouse-circle kr-uu-floating-ctl ${midBtnHeld ? "pressed" : ""}`}
                          style={{ width: 44, height: 44 }}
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
                          <UuMouseIcon highlight="middle" />
                        </button>

                        <div
                          role="slider"
                          aria-label="Scroll Wheel"
                          aria-valuenow={wheelThumbOffsetPx}
                          className="kr-uu-wheel-strip kr-uu-floating-ctl"
                          onPointerDown={(e) => {
                            e.stopPropagation();
                            e.currentTarget.setPointerCapture?.(e.pointerId);
                            wheelDragRef.current = {
                              active: true,
                              lastY: e.clientY,
                              startY: e.clientY,
                            };
                          }}
                          onPointerMove={(e) => {
                            e.stopPropagation();
                            if (!wheelDragRef.current.active) return;
                            const dy = e.clientY - wheelDragRef.current.lastY;
                            wheelDragRef.current.lastY = e.clientY;
                            const offset = Math.max(
                              -30,
                              Math.min(30, e.clientY - wheelDragRef.current.startY)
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
                            className="kr-uu-wheel-thumb"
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
                                background: "#2563eb",
                              }}
                            />
                            <svg width="10" height="7" viewBox="0 0 10 7" fill="currentColor">
                              <path d="M5 7L0.5 0.5H9.5L5 7Z" />
                            </svg>
                          </div>
                        </div>
                      </div>

                      {/* Bottom-Center Left Mouse (hold-to-drag!) + Right Mouse Pair */}
                      <div
                        style={{
                          position: "absolute",
                          left: "50%",
                          bottom: 16,
                          transform: "translateX(-50%)",
                          display: "flex",
                          alignItems: "center",
                          gap: 22,
                        }}
                      >
                        <button
                          type="button"
                          aria-label="Left Click / Hold to Drag"
                          className={`kr-uu-mouse-circle kr-uu-floating-ctl ${leftBtnHeld ? "pressed" : ""}`}
                          onPointerDown={(e) => {
                            e.stopPropagation();
                            e.currentTarget.setPointerCapture?.(e.pointerId);
                            setLeftBtnHeld(true);
                            navigator.vibrate?.(8);
                            onFloatingMouseButton?.(0x01, true);
                          }}
                          onPointerUp={(e) => {
                            e.stopPropagation();
                            setLeftBtnHeld(false);
                            onFloatingMouseButton?.(0x01, false);
                          }}
                          onPointerCancel={(e) => {
                            e.stopPropagation();
                            setLeftBtnHeld(false);
                            onFloatingMouseButton?.(0x01, false);
                          }}
                        >
                          <UuMouseIcon highlight="left" />
                        </button>

                        <button
                          type="button"
                          aria-label="Right Click"
                          className={`kr-uu-mouse-circle kr-uu-floating-ctl ${rightBtnHeld ? "pressed" : ""}`}
                          onPointerDown={(e) => {
                            e.stopPropagation();
                            e.currentTarget.setPointerCapture?.(e.pointerId);
                            setRightBtnHeld(true);
                            navigator.vibrate?.(10);
                            onFloatingMouseButton?.(0x02, true);
                          }}
                          onPointerUp={(e) => {
                            e.stopPropagation();
                            setRightBtnHeld(false);
                            onFloatingMouseButton?.(0x02, false);
                          }}
                          onPointerCancel={(e) => {
                            e.stopPropagation();
                            setRightBtnHeld(false);
                            onFloatingMouseButton?.(0x02, false);
                          }}
                        >
                          <UuMouseIcon highlight="right" />
                        </button>
                      </div>
                    </div>
                  )}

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

              {/* Mobile Floating Soft Keyboard & Special Key Strip (positioned cleanly above OS IME) */}
              {mobileKeyboardOpen && (
                <div
                  className="kr-show-mobile"
                  style={{
                    flexDirection: "column",
                    gap: 8,
                    padding: `8px 10px ${keyboardInsetPx > 0 ? keyboardInsetPx + 6 : 8}px`,
                    background: "#121318",
                    borderTop: "1px solid rgba(255,255,255,0.12)",
                    zIndex: 25,
                  }}
                >
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 6,
                      overflowX: "auto",
                      paddingBottom: 2,
                      scrollbarWidth: "none",
                    }}
                  >
                    {onToggleStickyModifier &&
                      isDesktopTarget &&
                      [
                        { bit: 0x01, label: "Ctrl" },
                        { bit: 0x08, label: isMacTarget ? "Cmd" : "Win" },
                        { bit: 0x04, label: isMacTarget ? "Opt" : "Alt" },
                        { bit: 0x02, label: "Shift" },
                      ].map((m) => (
                        <button
                          key={m.bit}
                          type="button"
                          className={`kr-btn ${(stickyModifiers & m.bit) !== 0 ? "primary" : ""}`}
                          style={{ height: 30, minHeight: 30, padding: "0 10px", fontSize: 12, flexShrink: 0 }}
                          onClick={() => onToggleStickyModifier(m.bit)}
                        >
                          {m.label}
                        </button>
                      ))}
                    {onTapVirtualHidKey &&
                      [
                        { u: 0x29, l: "Esc" },
                        { u: 0x2b, l: "Tab" },
                        { u: 0x2a, l: "⌫" },
                        { u: 0x28, l: "↵" },
                        { u: 0x50, l: "←" },
                        { u: 0x52, l: "↑" },
                        { u: 0x51, l: "↓" },
                        { u: 0x4f, l: "→" },
                      ].map((k) => (
                        <button
                          key={k.u}
                          type="button"
                          className="kr-btn"
                          style={{ height: 30, minHeight: 30, padding: "0 10px", fontSize: 12, flexShrink: 0 }}
                          onClick={() => onTapVirtualHidKey(k.u)}
                        >
                          {k.l}
                        </button>
                      ))}
                    {onSendKeyCombo && isDesktopTarget && (
                      <>
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 30, minHeight: 30, padding: "0 10px", fontSize: 12, flexShrink: 0 }}
                          onClick={() => onSendKeyCombo(isMacTarget ? "cmd_c" : "ctrl_c")}
                        >
                          {t("stage.mobileCopyBtn")}
                        </button>
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 30, minHeight: 30, padding: "0 10px", fontSize: 12, flexShrink: 0 }}
                          onClick={() => onSendKeyCombo(isMacTarget ? "cmd_v" : "ctrl_v")}
                        >
                          {t("stage.mobilePasteBtn")}
                        </button>
                      </>
                    )}
                  </div>

                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    <input
                      ref={mobileInputRef}
                      className="kr-input"
                      style={{ flex: 1, minWidth: 0, height: 38, fontSize: 14 }}
                      value={quickTextInput}
                      onChange={(e) => setQuickTextInput(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          e.preventDefault();
                          if (quickTextInput) {
                            onSendText();
                          } else {
                            onTapVirtualHidKey?.(0x28);
                          }
                        } else if (e.key === "Backspace" && !quickTextInput) {
                          e.preventDefault();
                          onTapVirtualHidKey?.(0x2a);
                        }
                      }}
                      placeholder={t("stage.textInputPlaceholder")}
                    />
                    <button
                      type="button"
                      className="kr-btn primary"
                      style={{ height: 38, minHeight: 38, padding: "0 14px", flexShrink: 0 }}
                      onClick={() => {
                        if (quickTextInput) {
                          onSendText();
                        } else {
                          onTapVirtualHidKey?.(0x28);
                        }
                      }}
                    >
                      {t("stage.sendTextBtn")}
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 38, minHeight: 38, padding: "0 10px", flexShrink: 0 }}
                      onClick={() => setMobileKeyboardOpen(false)}
                    >
                      ✕
                    </button>
                  </div>
                </div>
              )}

              {/* UU-Remote 4-Slot Mobile Bottom Bar */}
              <div className="kr-uu-bottom-bar">
                {isDesktopTarget ? (
                  <>
                    <button
                      type="button"
                      className="kr-uu-bar-btn"
                      onClick={() => onSendKeyCombo?.("mission_control")}
                    >
                      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                        <rect x="3" y="4" width="8" height="7" rx="1.5" />
                        <rect x="13" y="4" width="8" height="7" rx="1.5" />
                        <rect x="3" y="13" width="8" height="7" rx="1.5" />
                        <rect x="13" y="13" width="8" height="7" rx="1.5" />
                      </svg>
                      <span>{t("stage.mobileShowWindows")}</span>
                    </button>

                    <button
                      type="button"
                      className="kr-uu-bar-btn"
                      onClick={() => onSendKeyCombo?.("show_desktop")}
                    >
                      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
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
                      className="kr-uu-bar-btn"
                      onClick={() => onSendNav("back")}
                    >
                      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                        <polyline points="15 18 9 12 15 6" />
                      </svg>
                      <span>{t("stage.navBack")}</span>
                    </button>

                    <button
                      type="button"
                      className="kr-uu-bar-btn"
                      onClick={() => onSendNav("home")}
                    >
                      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                        <circle cx="12" cy="12" r="8" />
                      </svg>
                      <span>{t("stage.navHome")}</span>
                    </button>
                  </>
                )}

                <button
                  type="button"
                  className={`kr-uu-bar-btn ${mobileKeyboardOpen ? "active" : ""}`}
                  onClick={() => setMobileKeyboardOpen((v) => !v)}
                >
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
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
                  className={`kr-uu-bar-btn ${mobileActionsOpen ? "active" : ""}`}
                  onClick={() => setMobileActionsOpen(true)}
                >
                  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                    <rect x="3" y="5" width="18" height="5" rx="2.5" />
                    <circle cx="8" cy="7.5" r="1" fill="currentColor" />
                    <rect x="3" y="14" width="18" height="5" rx="2.5" />
                    <circle cx="16" cy="16.5" r="1" fill="currentColor" />
                  </svg>
                  <span>{t("stage.mobileActions")}</span>
                </button>
              </div>

              {/* UU-Remote Mobile Actions Bottom Sheet */}
              {mobileActionsOpen && (
                <div
                  className="kr-uu-sheet-backdrop"
                  onClick={() => setMobileActionsOpen(false)}
                >
                  <div
                    className="kr-uu-sheet"
                    onClick={(e) => e.stopPropagation()}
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
                        <div style={{ fontSize: 15, fontWeight: 700, color: "#fff" }}>
                          {activeTarget.name} · {activeHost.host_name}
                        </div>
                        <div style={{ fontSize: 11.5, color: "#a1a1aa", marginTop: 2 }}>
                          {frameW}×{frameH} · {streamStats.fps > 0 ? `${streamStats.fps} FPS` : "60Hz"} ·{" "}
                          {activeHost.transport_kind === "direct_p2p"
                            ? t("stage.transportDirect")
                            : t("stage.transportRelay")}
                        </div>
                      </div>
                      <div style={{ display: "flex", alignItems: "center", gap: 8, flexShrink: 0 }}>
                        <button
                          type="button"
                          className="kr-btn danger"
                          style={{ height: 34, minHeight: 34, padding: "0 12px" }}
                          onClick={() => {
                            setMobileActionsOpen(false);
                            onBackToDevices();
                          }}
                        >
                          {t("stage.mobileExitSession")}
                        </button>
                        <button
                          type="button"
                          className="kr-btn"
                          style={{ height: 34, minHeight: 34, padding: "0 12px" }}
                          onClick={() => setMobileActionsOpen(false)}
                        >
                          {t("stage.mobileCloseSheet")}
                        </button>
                      </div>
                    </div>

                    {/* Pointer & Touch Mode */}
                    {isDesktopTarget && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                        <div style={{ fontSize: 12, fontWeight: 600, color: "#a1a1aa" }}>
                          {t("stage.mobileTouchModeSection")}
                        </div>
                        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                          <button
                            type="button"
                            className={`kr-btn ${desktopTouchMode === "trackpad" ? "primary" : ""}`}
                            onClick={() => onChangeDesktopTouchMode?.("trackpad")}
                          >
                            {t("stage.touchModeTrackpad")}
                          </button>
                          <button
                            type="button"
                            className={`kr-btn ${desktopTouchMode === "touch" ? "primary" : ""}`}
                            onClick={() => onChangeDesktopTouchMode?.("touch")}
                          >
                            {t("stage.touchModeDirect")}
                          </button>
                        </div>
                        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
                          <button
                            type="button"
                            className={`kr-btn ${floatingMouseVisible ? "active" : ""}`}
                            onClick={() => setFloatingMouseVisible((v) => !v)}
                          >
                            {t("stage.mobileFloatingMouseLabel")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onResetViewport?.();
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.mobileResetZoomBtn")}
                          </button>
                        </div>
                      </div>
                    )}

                    {/* Video Quality Presets */}
                    {onChangeQualityPreset && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                        <div style={{ fontSize: 12, fontWeight: 600, color: "#a1a1aa" }}>
                          {t("stage.mobileQualitySection")}
                        </div>
                        <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 6 }}>
                          {(["auto", "smooth", "balanced", "ultra"] as StreamQualityPreset[]).map((q) => (
                            <button
                              key={q}
                              type="button"
                              className={`kr-btn ${qualityPreset === q ? "primary" : ""}`}
                              style={{ padding: "0 6px", fontSize: 12 }}
                              onClick={() => onChangeQualityPreset(q)}
                            >
                              {q === "auto"
                                ? t("stage.qualityAuto")
                                : q === "smooth"
                                ? t("stage.qualitySmooth")
                                : q === "balanced"
                                ? t("stage.qualityBalanced")
                                : t("stage.qualityUltra")}
                            </button>
                          ))}
                        </div>
                      </div>
                    )}

                    {/* Multi-Monitor / Wall Target Switcher */}
                    {switchableTargets.length > 1 && (
                      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                        <div style={{ fontSize: 12, fontWeight: 600, color: "#a1a1aa" }}>
                          {t("stage.mobileMonitorSection")}
                        </div>
                        <div style={{ display: "flex", gap: 8, overflowX: "auto", paddingBottom: 2 }}>
                          {switchableTargets.map(({ host: h, target: tg }) => {
                            const selected =
                              activeHost.host_id === h.host_id && activeTarget.id === tg.id;
                            return (
                              <button
                                key={`${h.host_id}:${tg.id}`}
                                type="button"
                                className={`kr-btn ${selected ? "primary" : ""}`}
                                style={{ flexShrink: 0 }}
                                onClick={() => {
                                  onSelectTarget(h, tg);
                                  setMobileActionsOpen(false);
                                }}
                              >
                                {tg.name}
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}

                    {/* Quick System Shortcuts */}
                    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                      <div style={{ fontSize: 12, fontWeight: 600, color: "#a1a1aa" }}>
                        {t("stage.mobileShortcutsSection")}
                      </div>
                      {isDesktopTarget ? (
                        <div style={{ display: "grid", gridTemplateColumns: "repeat(3, 1fr)", gap: 8 }}>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.("alt_tab");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.desktopSwitchApp")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd_space" : "task_manager");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {isMacTarget ? t("stage.desktopSpotlight") : t("stage.desktopTaskMgr")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.("lock_screen");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.desktopLockScreen")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd_c" : "ctrl_c");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.mobileCopyBtn")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd_v" : "ctrl_v");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.mobilePasteBtn")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => {
                              onSendKeyCombo?.(isMacTarget ? "cmd_a" : "ctrl_a");
                              setMobileActionsOpen(false);
                            }}
                          >
                            {t("stage.mobileSelectAllBtn")}
                          </button>
                        </div>
                      ) : (
                        <div style={{ display: "grid", gridTemplateColumns: "repeat(4, 1fr)", gap: 8 }}>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => onSendNav("recents")}
                          >
                            {t("stage.navRecents")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => onSendNav("vol_up")}
                          >
                            {t("stage.navVolUp")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => onSendNav("vol_down")}
                          >
                            {t("stage.navVolDown")}
                          </button>
                          <button
                            type="button"
                            className="kr-btn"
                            onClick={() => onSendNav("rotate")}
                          >
                            {t("stage.navRotate")}
                          </button>
                        </div>
                      )}
                    </div>

                    {/* Clipboard Sync */}
                    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                      <div style={{ fontSize: 12, fontWeight: 600, color: "#a1a1aa" }}>
                        {t("stage.mobileClipboardSection")}
                      </div>
                      <div style={{ display: "grid", gridTemplateColumns: "repeat(3, 1fr)", gap: 8 }}>
                        <button
                          type="button"
                          className={`kr-btn ${autoClipboard ? "active" : ""}`}
                          onClick={onToggleAutoClipboard}
                        >
                          {t("stage.autoClipBtn")}
                        </button>
                        <button
                          type="button"
                          className="kr-btn"
                          onClick={() => {
                            onPushClipboard();
                            setMobileActionsOpen(false);
                          }}
                        >
                          {t("stage.pushClipBtn")}
                        </button>
                        <button
                          type="button"
                          className="kr-btn"
                          onClick={() => {
                            onPullClipboard();
                            setMobileActionsOpen(false);
                          }}
                        >
                          {t("stage.pullClipBtn")}
                        </button>
                      </div>
                    </div>
                  </div>
                </div>
              )}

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
