import { useState, type RefObject } from "react";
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
  onCanvasPointer: (phase: "down" | "move" | "up", e: React.PointerEvent<HTMLCanvasElement>) => void;
  onCanvasWheel?: (e: React.WheelEvent<HTMLCanvasElement>) => void;
  onDesktopRightClick?: () => void;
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

export function RemoteStageView(props: RemoteStageViewProps) {
  const {
    t,
    account,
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
    onCanvasPointer,
    onCanvasWheel,
    onDesktopRightClick,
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
    onOpenAuthModal,
  } = props;

  const [toolbarCollapsed, setToolbarCollapsed] = useState(false);
  const [keybarOpen, setKeybarOpen] = useState(false);
  const [isFullscreen, setIsFullscreen] = useState(false);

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

  return (
    <main
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 0,
        background: "var(--bg-stage-grad)",
        display: "flex",
        flexDirection: "column",
      }}
    >
      {/* Top Switcher Bar: shows ONLY explicitly added Screen Wall items (or single-VM title in standalone window) */}
      {(singleWindowMode ? activeTarget != null : wallEntries.length > 0) && (
        <div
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
          const frameW = Math.max(1, streamStats.w || activeTarget.resolution[0] || 1280);
          const frameH = Math.max(1, streamStats.h || activeTarget.resolution[1] || 720);
          const isStopped = activeTarget.status === "stopped" || activeTarget.status === "failed";
          const isStarting = activeTarget.status === "starting";
          const showPreFrameCard = isStopped || !hasFirstFrame;

          return (
            <>
              <div className="kr-stage-viewport-wrap" style={{ position: "relative" }}>
                <div
                  ref={stageBoxRef}
                  className="kr-stage-frame-box"
                  style={{
                    width: `min(100cqw, calc(100cqh * ${frameW} / ${frameH}))`,
                    height: `min(100cqh, calc(100cqw * ${frameH} / ${frameW}))`,
                    background: hasFirstFrame && !isStopped ? "#000" : "var(--bg-surface)",
                    overflow: "hidden",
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
                        isDesktopTarget && viewport.zoom > 1.001
                          ? `scale(${viewport.zoom}) translate3d(${viewport.panX * 100}%, ${viewport.panY * 100}%, 0)`
                          : undefined,
                      willChange: isDesktopTarget && viewport.zoom > 1.001 ? "transform" : undefined,
                    }}
                  >
                    <canvas
                      ref={canvasRef}
                      onPointerDown={(e) => onCanvasPointer("down", e)}
                      onPointerMove={(e) => onCanvasPointer("move", e)}
                      onPointerUp={(e) => onCanvasPointer("up", e)}
                      onPointerCancel={(e) => onCanvasPointer("up", e)}
                      onWheel={(e) => onCanvasWheel?.(e)}
                      onContextMenu={(e) => {
                        if (isDesktopTarget) e.preventDefault();
                      }}
                      style={{
                        width: "100%",
                        height: "100%",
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
                      virtualCursor?.visible && (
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
                                border: "2px solid #22c55e",
                                background: "rgba(34, 197, 94, 0.22)",
                              }}
                            />
                          )}
                          <svg
                            width="22"
                            height="22"
                            viewBox="0 0 24 24"
                            style={{ filter: "drop-shadow(0 1px 2px rgba(0,0,0,0.85))" }}
                          >
                            <path
                              d="M3 2 L3 19 L8 14.5 L11.5 21 L14 19.7 L10.6 13.3 L17.2 13.3 Z"
                              fill="#ffffff"
                              stroke="#111827"
                              strokeWidth="1.6"
                              strokeLinejoin="round"
                            />
                          </svg>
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
                          className="kr-btn primary"
                          onClick={() => onStartTarget(activeHost.host_id, activeTarget.id)}
                        >
                          {t("stage.startNowBtn")}
                        </button>
                      )}

                      {!isStopped && streamStale && (
                        <button
                          type="button"
                          className="kr-btn primary"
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
                      style={{
                        position: "absolute",
                        top: 12,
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
                        zIndex: 4,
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
                        : b.action.kind === "tap" || b.action.kind === "rapid_tap" || b.action.kind === "auto_click"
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
                {isDesktopTarget && toolbarCollapsed && (
                  <button
                    type="button"
                    className="kr-btn primary"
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

          {isDesktopTarget && keybarOpen && !toolbarCollapsed && (
            <div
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
                    {
                      bit: 0x08,
                      label: activeTarget.capabilities.node_kind === "mac_os_desktop" ? "Cmd" : "Win",
                    },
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
                    onClick={() =>
                      onSendKeyCombo(
                        activeTarget.capabilities.node_kind === "mac_os_desktop"
                          ? "cmd_space"
                          : "task_manager"
                      )
                    }
                  >
                    {activeTarget.capabilities.node_kind === "mac_os_desktop"
                      ? t("stage.desktopSpotlight")
                      : t("stage.desktopTaskMgr")}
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
                <button className="kr-btn" onClick={() => onSendNav("back")}>{t("stage.navBack")}</button>
                <button className="kr-btn" onClick={() => onSendNav("home")}>{t("stage.navHome")}</button>
                <button className="kr-btn" onClick={() => onSendNav("recents")}>{t("stage.navRecents")}</button>
                <button className="kr-btn" onClick={() => onSendNav("vol_up")}>{t("stage.navVolUp")}</button>
                <button className="kr-btn" onClick={() => onSendNav("vol_down")}>{t("stage.navVolDown")}</button>
                <button className="kr-btn" onClick={() => onSendNav("rotate")}>{t("stage.navRotate")}</button>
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
              <button className="kr-btn" onClick={onPushClipboard}>{t("stage.pushClipBtn")}</button>
              <button className="kr-btn" onClick={onPullClipboard}>{t("stage.pullClipBtn")}</button>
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
            textAlign: "center",
            padding: 28,
          }}
        >
          <div style={{ fontSize: 18, fontWeight: 700, marginBottom: 8 }}>{t("stage.emptyTitle")}</div>
          <div style={{ fontSize: 13, color: "var(--text-secondary)", maxWidth: 460, lineHeight: 1.6 }}>
            {t("stage.emptyDesc")}
          </div>
          <div style={{ display: "flex", gap: 10, marginTop: 16, flexWrap: "wrap", justifyContent: "center" }}>
            <button className="kr-btn primary" onClick={onBackToDevices}>
              {t("stage.openManagerBtn")}
            </button>
            {!account?.signed_in && (
              <button className="kr-btn" onClick={onOpenAuthModal}>
                {t("app.signInBtn")}
              </button>
            )}
          </div>
        </div>
      )}
    </main>
  );
}
