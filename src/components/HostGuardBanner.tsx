import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { remoteApi } from "../api/remote";
import type { ActiveControllerSessionView, AgentHostStatusView } from "../types/remote";

type TranslateFn = (key: string, params?: Record<string, string | number>) => string;

function formatElapsedClock(connectedAtMs: number, nowMs: number): string {
  const sec = Math.max(0, Math.floor((nowMs - connectedAtMs) / 1000));
  const h = Math.floor(sec / 3600);
  const m = Math.floor((sec % 3600) / 60);
  const s = sec % 60;
  if (h > 0) {
    return `${String(h).padStart(2, "0")}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
}

export function formatControllerActivityText(
  t: TranslateFn,
  sess: ActiveControllerSessionView
): string {
  const rawDetail = (sess.last_activity_detail ?? "").trim();
  const shortDetail = rawDetail ? rawDetail.split(/[\\/]/).pop() ?? rawDetail : "";
  switch (sess.last_activity_kind) {
    case "mouse_click":
      return t("kuku.guardActMouseClick");
    case "mouse_move":
      return t("kuku.guardActMouseMove");
    case "mouse_scroll":
      return t("kuku.guardActMouseScroll");
    case "keyboard_input":
      return t("kuku.guardActKeyboard");
    case "shortcut_combo":
      return shortDetail
        ? t("kuku.guardActShortcutWith", { key: shortDetail })
        : t("kuku.guardActShortcut");
    case "touch_control":
      return t("kuku.guardActTouch");
    case "system_nav":
      return t("kuku.guardActNav");
    case "gamepad_input":
      return t("kuku.guardActGamepad");
    case "clipboard_sync":
      return t("kuku.guardActClipboard");
    case "file_upload":
      return shortDetail
        ? t("kuku.guardActFileUploadWith", { name: shortDetail })
        : t("kuku.guardActFileUpload");
    case "apk_install":
      return shortDetail
        ? t("kuku.guardActApkInstallWith", { name: shortDetail })
        : t("kuku.guardActApkInstall");
    case "file_download":
      return shortDetail
        ? t("kuku.guardActFileDownloadWith", { name: shortDetail })
        : t("kuku.guardActFileDownload");
    case "launch_app":
      return shortDetail
        ? t("kuku.guardActLaunchAppWith", { name: shortDetail })
        : t("kuku.guardActLaunchApp");
    case "privacy_blackout":
      return t("kuku.guardActBlackout");
    default:
      return t("kuku.guardActViewing");
  }
}

/**
 * Standalone Always-On-Top transparent floating security capsule (`?view=host-guard`) rendered on
 * Desktop (`macOS`, `Windows`, `Linux`) whenever ≥1 remote controller is connected.
 */
export function HostGuardFloatingWindow({ t }: { t: TranslateFn }) {
  const [status, setStatus] = useState<AgentHostStatusView | null>(null);
  const [collapsed, setCollapsed] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    document.documentElement.style.background = "transparent";
    document.body.style.background = "transparent";
    document.body.style.margin = "0";
    document.body.style.overflow = "hidden";

    const pull = () => {
      void remoteApi.getAgentHostStatus().then(setStatus).catch(() => {});
    };
    pull();
    const poll = window.setInterval(() => {
      setNowMs(Date.now());
      pull();
    }, 900);

    let unlisten: (() => void) | undefined;
    void listen("agent-host-guard-updated", pull).then((fn) => {
      unlisten = fn;
    });

    return () => {
      window.clearInterval(poll);
      unlisten?.();
    };
  }, []);

  const toggleCollapsed = (next: boolean) => {
    setCollapsed(next);
    const win = getCurrentWindow();
    void win
      .setSize(next ? new LogicalSize(164, 42) : new LogicalSize(448, 56))
      .catch(() => {});
  };

  const startDrag = (e: React.PointerEvent) => {
    const tag = (e.target as HTMLElement | null)?.tagName?.toLowerCase();
    if (tag === "button") return;
    void getCurrentWindow().startDragging().catch(() => {});
  };

  const controllers = status?.active_controllers ?? [];
  const primary = controllers[0];
  if (!primary) {
    return <div style={{ width: "100%", height: "100%", background: "transparent" }} />;
  }

  const elapsed = formatElapsedClock(primary.connected_at_ms, nowMs);
  const actText = formatControllerActivityText(t, primary);

  if (collapsed) {
    return (
      <div
        onPointerDown={startDrag}
        style={{
          width: "100%",
          height: "100%",
          boxSizing: "border-box",
          padding: "3px 6px",
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          userSelect: "none",
          cursor: "grab",
        }}
      >
        <div
          style={{
            width: "100%",
            height: 34,
            borderRadius: 999,
            background: "rgba(15, 23, 42, 0.94)",
            border: "1px solid rgba(16, 185, 129, 0.68)",
            boxShadow: "0 6px 18px rgba(0, 0, 0, 0.42)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            padding: "0 10px",
            gap: 6,
            color: "#f8fafc",
            fontSize: 12,
            fontWeight: 600,
          }}
        >
          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
            <span
              style={{
                width: 8,
                height: 8,
                borderRadius: 999,
                background: "#10b981",
                boxShadow: "0 0 8px #10b981",
              }}
            />
            <span>{elapsed}</span>
          </span>
          <button
            type="button"
            onClick={() => toggleCollapsed(false)}
            style={{
              border: "none",
              borderRadius: 999,
              background: "rgba(255, 255, 255, 0.14)",
              color: "#fff",
              fontSize: 11,
              fontWeight: 600,
              padding: "3px 8px",
              cursor: "pointer",
            }}
          >
            {t("kuku.guardExpandBtn")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div
      onPointerDown={startDrag}
      style={{
        width: "100%",
        height: "100%",
        boxSizing: "border-box",
        padding: "3px 5px",
        display: "flex",
        alignItems: "center",
        userSelect: "none",
        cursor: "grab",
      }}
    >
      <div
        style={{
          width: "100%",
          height: 48,
          borderRadius: 999,
          background: "rgba(15, 23, 42, 0.95)",
          border: "1px solid rgba(16, 185, 129, 0.68)",
          boxShadow: "0 8px 24px rgba(0, 0, 0, 0.48)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 8px 0 13px",
          gap: 9,
          color: "#f8fafc",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0, flex: 1 }}>
          <span
            style={{
              width: 9,
              height: 9,
              borderRadius: 999,
              background: "#10b981",
              boxShadow: "0 0 10px #10b981",
              flexShrink: 0,
            }}
          />
          <div style={{ display: "flex", flexDirection: "column", minWidth: 0, flex: 1 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 12,
                fontWeight: 700,
                color: "#fff",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {controllers.length > 1
                  ? t("kuku.guardTitleMulti", {
                      count: controllers.length,
                      name: primary.client_name,
                    })
                  : t("kuku.guardTitleSingle", { name: primary.client_name })}
              </span>
              <span
                style={{
                  fontSize: 10.5,
                  fontVariantNumeric: "tabular-nums",
                  color: "#94a3b8",
                  flexShrink: 0,
                }}
              >
                {elapsed}
              </span>
            </div>
            <div
              style={{
                fontSize: 11,
                color: "#6ee7b7",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {actText}
            </div>
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
          <button
            type="button"
            onClick={() => {
              void remoteApi.disconnectActiveAgentSessions("desktop_guard_disconnect");
            }}
            style={{
              border: "none",
              borderRadius: 999,
              background: "#dc2626",
              color: "#fff",
              fontSize: 11.5,
              fontWeight: 700,
              padding: "5px 11px",
              cursor: "pointer",
            }}
          >
            {t("kuku.guardDisconnectBtn")}
          </button>
          <button
            type="button"
            onClick={() => {
              void remoteApi.stopAllAgentSessions("desktop_guard_pause_host");
            }}
            style={{
              border: "1px solid rgba(255,255,255,0.18)",
              borderRadius: 999,
              background: "rgba(255,255,255,0.08)",
              color: "#e2e8f0",
              fontSize: 11,
              fontWeight: 600,
              padding: "4px 9px",
              cursor: "pointer",
            }}
          >
            {t("kuku.guardPauseHostBtn")}
          </button>
          <button
            type="button"
            title={t("kuku.guardCollapseBtn")}
            onClick={() => toggleCollapsed(true)}
            style={{
              border: "none",
              borderRadius: 999,
              background: "transparent",
              color: "#94a3b8",
              fontSize: 12,
              padding: "4px 6px",
              cursor: "pointer",
            }}
          >
            –
          </button>
        </div>
      </div>
    </div>
  );
}

/**
 * In-app live security banner displayed inside `KuKu Remote` on both Desktop and Mobile whenever
 * this device is actively being controlled.
 */
export function InAppHostGuardStrip({
  t,
  controllers,
  onDisconnectActive,
  onStopHosting,
}: {
  t: TranslateFn;
  controllers: ActiveControllerSessionView[];
  onDisconnectActive: () => void;
  onStopHosting: () => void;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    if (controllers.length === 0) return;
    const timer = window.setInterval(() => setNowMs(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [controllers.length]);

  const primary = controllers[0];
  if (!primary) return null;

  const elapsed = formatElapsedClock(primary.connected_at_ms, nowMs);
  const actText = formatControllerActivityText(t, primary);

  return (
    <div
      style={{
        margin: "8px 14px 0",
        padding: "8px 12px",
        borderRadius: 12,
        background: "rgba(16, 185, 129, 0.12)",
        border: "1px solid rgba(16, 185, 129, 0.45)",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 10,
        flexWrap: "wrap",
      }}
    >
      <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0, flex: 1 }}>
        <span
          style={{
            width: 8,
            height: 8,
            borderRadius: 999,
            background: "var(--online)",
            boxShadow: "0 0 8px var(--online)",
            flexShrink: 0,
          }}
        />
        <div style={{ minWidth: 0 }}>
          <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-strong)" }}>
            {controllers.length > 1
              ? t("kuku.guardTitleMulti", {
                  count: controllers.length,
                  name: primary.client_name,
                })
              : t("kuku.guardTitleSingle", { name: primary.client_name })}{" "}
            <span style={{ fontWeight: 500, color: "var(--text-muted)", fontSize: 11.5 }}>
              ({primary.client_platform} · {elapsed})
            </span>
          </div>
          <div style={{ fontSize: 11.5, color: "var(--online-text)" }}>{actText}</div>
        </div>
      </div>
      <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
        <button
          type="button"
          className="kr-btn danger"
          style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
          onClick={onDisconnectActive}
        >
          {t("kuku.guardDisconnectBtn")}
        </button>
        <button
          type="button"
          className="kr-btn"
          style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
          onClick={onStopHosting}
        >
          {t("kuku.guardPauseHostBtn")}
        </button>
      </div>
    </div>
  );
}
