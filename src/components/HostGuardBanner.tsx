import { useEffect, useState } from "react";
import { listenHostEvent as listen, remoteApi } from "../api/remote";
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
    case "terminal_open":
    case "mcp_terminal_open":
      return t("terminal.toolRemoteTerminal");
    case "exec_command":
    case "mcp_exec_command":
      return shortDetail ? `CLI: ${shortDetail}` : "CLI";
    case "mcp_screen_capture":
    case "mcp_ui_tree":
      return "MCP";
    default:
      return t("kuku.guardActViewing");
  }
}

function stripLeadingEmoji(text: string): string {
  return text.replace(/^[^\p{L}\p{N}]+/u, "").trim() || text;
}

function resolveCurrentTheme(): "light" | "dark" {
  if (typeof window !== "undefined") {
    const attr = document.documentElement.getAttribute("data-theme");
    if (attr === "light" || attr === "dark") return attr;
    const saved = window.localStorage.getItem("kuku-remote-theme");
    if (saved === "light" || saved === "dark") return saved;
  }
  return "light";
}

/**
 * Standalone Always-On-Top rectangular security bar (`?view=host-guard`) rendered on
 * Desktop (`macOS`, `Windows`, `Linux`) whenever ≥1 remote controller is connected.
 * Matches the main window's Light/Dark surface and KuKu Logo brand accent (`#A855F7 -> #6366F1 -> #06B6D4`).
 */
export function HostGuardFloatingWindow({ t }: { t: TranslateFn }) {
  const [status, setStatus] = useState<AgentHostStatusView | null>(null);
  const [collapsed, setCollapsed] = useState(false);
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [uiTheme, setUiTheme] = useState<"light" | "dark">(() => resolveCurrentTheme());

  useEffect(() => {
    const syncTheme = () => {
      const next = resolveCurrentTheme();
      setUiTheme(next);
      const bg = next === "dark" ? "#181a24" : "#ffffff";
      document.documentElement.setAttribute("data-theme", next);
      document.documentElement.style.background = bg;
      document.body.style.background = bg;
      document.body.style.margin = "0";
      document.body.style.overflow = "hidden";
    };
    syncTheme();

    const onStorage = (ev: StorageEvent) => {
      if (!ev.key || ev.key === "kuku-remote-theme") {
        syncTheme();
      }
    };
    window.addEventListener("storage", onStorage);

    const pull = () => {
      if (typeof document !== "undefined" && document.hidden) return;
      syncTheme();
      void remoteApi.getAgentHostStatus().then(setStatus).catch(() => {});
    };
    pull();
    const poll = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      setNowMs(Date.now());
      pull();
    }, 900);

    const onVis = () => {
      if (!document.hidden) {
        setNowMs(Date.now());
        pull();
      }
    };
    document.addEventListener("visibilitychange", onVis);

    let unlisten: (() => void) | undefined;
    void listen("agent-host-guard-updated", () => {
      setNowMs(Date.now());
      syncTheme();
      void remoteApi.getAgentHostStatus().then(setStatus).catch(() => {});
    }).then((fn) => {
      unlisten = fn;
    });

    return () => {
      window.removeEventListener("storage", onStorage);
      document.removeEventListener("visibilitychange", onVis);
      window.clearInterval(poll);
      unlisten?.();
    };
  }, []);

  const toggleCollapsed = (next: boolean) => {
    setCollapsed(next);
    void remoteApi.setHostGuardCollapsed(next).catch(() => {});
  };

  const startDrag = (e: React.PointerEvent) => {
    const el = e.target as HTMLElement | null;
    if (el?.closest("button")) return;
    void remoteApi.startWindowDragging().catch(() => {});
  };

  const isDark = uiTheme === "dark";
  const surfaceBg = isDark ? "#181a24" : "#ffffff";
  const borderCol = isDark ? "#2d3144" : "#dfe3ee";
  const textStrong = isDark ? "#f4f5fa" : "#151826";
  const textSecondary = isDark ? "#9aa1b8" : "#646a82";
  const accentText = isDark ? "#818cf8" : "#4f46e5";
  const subtleBtnBg = isDark ? "#232738" : "#f3f4f9";
  const subtleBtnBorder = isDark ? "#353a52" : "#dcdfec";
  const subtleBtnText = isDark ? "#e2e6f3" : "#30354a";

  const controllers = status?.active_controllers ?? [];
  const primary = controllers[0];
  if (!primary) {
    return <div style={{ width: "100vw", height: "100vh", background: surfaceBg }} />;
  }

  const elapsed = formatElapsedClock(primary.connected_at_ms, nowMs);
  const actText = stripLeadingEmoji(formatControllerActivityText(t, primary));

  if (collapsed) {
    return (
      <div
        onPointerDown={startDrag}
        style={{
          width: "100vw",
          height: "100vh",
          boxSizing: "border-box",
          background: surfaceBg,
          border: `1px solid ${borderCol}`,
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 8px 0 0",
          userSelect: "none",
          cursor: "grab",
          overflow: "hidden",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", height: "100%", gap: 8 }}>
          <span
            aria-hidden="true"
            style={{
              width: 4,
              height: "100%",
              background: "linear-gradient(180deg, #a855f7 0%, #6366f1 52%, #06b6d4 100%)",
              flexShrink: 0,
            }}
          />
          <span
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              background: "#6366f1",
              boxShadow: "0 0 0 2px rgba(99, 102, 241, 0.2)",
              flexShrink: 0,
            }}
          />
          <span
            style={{
              color: textStrong,
              fontSize: 12,
              fontWeight: 600,
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {elapsed}
          </span>
        </div>
        <button
          type="button"
          onClick={() => toggleCollapsed(false)}
          style={{
            border: `1px solid ${subtleBtnBorder}`,
            borderRadius: 5,
            background: subtleBtnBg,
            color: subtleBtnText,
            fontSize: 11,
            fontWeight: 600,
            height: 24,
            padding: "0 9px",
            cursor: "pointer",
          }}
        >
          {t("kuku.guardExpandBtn")}
        </button>
      </div>
    );
  }

  return (
    <div
      onPointerDown={startDrag}
      style={{
        width: "100vw",
        height: "100vh",
        boxSizing: "border-box",
        background: surfaceBg,
        border: `1px solid ${borderCol}`,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        padding: "0 8px 0 0",
        gap: 10,
        userSelect: "none",
        cursor: "grab",
        overflow: "hidden",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          height: "100%",
          gap: 10,
          minWidth: 0,
          flex: 1,
        }}
      >
        <span
          aria-hidden="true"
          style={{
            width: 4,
            height: "100%",
            background: "linear-gradient(180deg, #a855f7 0%, #6366f1 52%, #06b6d4 100%)",
            flexShrink: 0,
          }}
        />
        <span
          aria-hidden="true"
          style={{
            width: 24,
            height: 24,
            borderRadius: 6,
            background: isDark
              ? "rgba(99, 102, 241, 0.18)"
              : "rgba(99, 102, 241, 0.10)",
            color: accentText,
            display: "inline-flex",
            alignItems: "center",
            justifyContent: "center",
            flexShrink: 0,
          }}
        >
          <svg
            width="13"
            height="13"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2.1"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <rect x="2" y="3" width="20" height="14" rx="2" />
            <line x1="8" y1="21" x2="16" y2="21" />
            <line x1="12" y1="17" x2="12" y2="21" />
          </svg>
        </span>
        <div style={{ display: "flex", flexDirection: "column", minWidth: 0, flex: 1, gap: 1 }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 6,
              fontSize: 12,
              fontWeight: 600,
              color: textStrong,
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
                fontSize: 11,
                fontWeight: 500,
                fontVariantNumeric: "tabular-nums",
                color: textSecondary,
                flexShrink: 0,
              }}
            >
              {elapsed}
            </span>
          </div>
          <div
            style={{
              fontSize: 11,
              color: accentText,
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
            border: "1px solid rgba(220, 38, 38, 0.25)",
            borderRadius: 6,
            background: isDark ? "rgba(220, 38, 38, 0.88)" : "#ef4444",
            color: "#ffffff",
            fontSize: 11.5,
            fontWeight: 600,
            height: 26,
            padding: "0 10px",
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
            border: `1px solid ${subtleBtnBorder}`,
            borderRadius: 6,
            background: subtleBtnBg,
            color: subtleBtnText,
            fontSize: 11,
            fontWeight: 600,
            height: 26,
            padding: "0 9px",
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
            borderRadius: 5,
            background: "transparent",
            color: textSecondary,
            fontSize: 13,
            width: 22,
            height: 26,
            padding: 0,
            cursor: "pointer",
          }}
        >
          –
        </button>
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
  const actText = stripLeadingEmoji(formatControllerActivityText(t, primary));

  return (
    <div
      style={{
        margin: "8px 14px 0",
        padding: "8px 12px",
        borderRadius: 8,
        background: "var(--accent-soft, rgba(99, 102, 241, 0.08))",
        border: "1px solid var(--accent-border, rgba(99, 102, 241, 0.28))",
        borderLeft: "3px solid #6366f1",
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
            background: "#6366f1",
            boxShadow: "0 0 0 2px rgba(99, 102, 241, 0.2)",
            flexShrink: 0,
          }}
        />
        <div style={{ minWidth: 0 }}>
          <div style={{ fontSize: 12.5, fontWeight: 600, color: "var(--text-strong)" }}>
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
          <div style={{ fontSize: 11.5, color: "var(--accent-text)" }}>{actText}</div>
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
