import { useEffect, useRef, useState } from "react";
import { capturePointerSafe, listenHostEvent as listen, remoteApi } from "../api/remote";
import { resolveIncomingControllerTransport } from "../utils/lanTransport";
import type {
  ActiveControllerSessionView,
  AgentHostStatusView,
  PendingControlApprovalView,
} from "../types/remote";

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

function collectActivePendingApprovals(
  single: PendingControlApprovalView | null | undefined,
  list: PendingControlApprovalView[] | undefined,
  nowMs: number
): PendingControlApprovalView[] {
  const map = new Map<string, PendingControlApprovalView>();
  if (Array.isArray(list)) {
    for (const item of list) {
      if (item && item.expires_at_ms > nowMs) {
        map.set(item.request_id, item);
      }
    }
  }
  if (single && single.expires_at_ms > nowMs && !map.has(single.request_id)) {
    map.set(single.request_id, single);
  }
  return Array.from(map.values()).sort((a, b) => a.expires_at_ms - b.expires_at_ms);
}

/**
 * Standalone Always-On-Top rectangular security bar (`?view=host-guard`) rendered on
 * Desktop (`macOS`, `Windows`, `Linux`) whenever >= 1 remote controller is connected OR
 * an incoming manual approval request (`status.pending_approval`) is awaiting top-right consent.
 */
export function HostGuardFloatingWindow({ t }: { t: TranslateFn }) {
  const [status, setStatus] = useState<AgentHostStatusView | null>(null);
  const [collapsed, setCollapsed] = useState(false);
  const [resolvingId, setResolvingId] = useState<string | null>(null);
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
    const clockTick = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      setNowMs(Date.now());
    }, 1000);
    const fallbackPoll = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      pull();
    }, 8000);

    const onVis = () => {
      if (!document.hidden) {
        setNowMs(Date.now());
        pull();
      }
    };
    document.addEventListener("visibilitychange", onVis);

    let unlistenGuard: (() => void) | undefined;
    let unlistenApproval: (() => void) | undefined;
    void listen("agent-host-guard-updated", () => {
      setNowMs(Date.now());
      syncTheme();
      void remoteApi.getAgentHostStatus().then(setStatus).catch(() => {});
    }).then((fn) => {
      unlistenGuard = fn;
    });
    void listen("incoming-control-approval", () => {
      setNowMs(Date.now());
      syncTheme();
      setCollapsed(false);
      void remoteApi.setHostGuardCollapsed(false).catch(() => {});
      void remoteApi.getAgentHostStatus().then(setStatus).catch(() => {});
    }).then((fn) => {
      unlistenApproval = fn;
    });

    return () => {
      window.removeEventListener("storage", onStorage);
      document.removeEventListener("visibilitychange", onVis);
      window.clearInterval(clockTick);
      window.clearInterval(fallbackPoll);
      unlistenGuard?.();
      unlistenApproval?.();
    };
  }, []);

  const toggleCollapsed = (next: boolean) => {
    setCollapsed(next);
    void remoteApi.setHostGuardCollapsed(next).catch(() => {});
  };

  const dragRef = useRef<{
    pointerId: number;
    lastScreenX: number;
    lastScreenY: number;
  } | null>(null);

  const handleDragPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const el = e.target as HTMLElement | null;
    if (el?.closest("button")) return;
    dragRef.current = {
      pointerId: e.pointerId,
      lastScreenX: e.screenX,
      lastScreenY: e.screenY,
    };
    capturePointerSafe(e.currentTarget, e.pointerId);
  };

  const handleDragPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== e.pointerId) return;
    const dx = Math.round(e.screenX - drag.lastScreenX);
    const dy = Math.round(e.screenY - drag.lastScreenY);
    if (dx === 0 && dy === 0) return;
    drag.lastScreenX += dx;
    drag.lastScreenY += dy;
    void remoteApi.moveHostGuardWindow(dx, dy).catch(() => {});
  };

  const handleDragPointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragRef.current && dragRef.current.pointerId === e.pointerId) {
      dragRef.current = null;
      try {
        if (e.currentTarget.hasPointerCapture?.(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
        }
      } catch {
        // ignore
      }
    }
  };

  const handleResolveApproval = (reqId: string, approved: boolean) => {
    if (resolvingId === reqId) return;
    setResolvingId(reqId);
    void remoteApi
      .resolveManualApproval(reqId, approved, approved)
      .then((next) => setStatus(next))
      .catch(() => {})
      .finally(() => setResolvingId(null));
  };

  const isDark = uiTheme === "dark";
  const surfaceBg = isDark ? "#181a24" : "#ffffff";
  const borderCol = isDark ? "#2d3144" : "#dfe3ee";
  const textStrong = isDark ? "#f4f5fa" : "#151826";
  const textSecondary = isDark ? "#9aa1b8" : "#646a82";
  const accentText = isDark ? "var(--accent-text, #93c5fd)" : "var(--accent-text, #1d4ed8)";
  const subtleBtnBg = isDark ? "#232738" : "#f3f4f9";
  const subtleBtnBorder = isDark ? "#353a52" : "#dcdfec";
  const subtleBtnText = isDark ? "#e2e6f3" : "#30354a";

  const controllers = status?.active_controllers ?? [];
  const primary = controllers[0];
  const pendingApprovals = collectActivePendingApprovals(
    status?.pending_approval,
    status?.pending_approvals,
    nowMs
  );
  const pendingReq = pendingApprovals[0] ?? null;
  const extraPendingCount = Math.max(0, pendingApprovals.length - 1);

  if (!primary && !pendingReq) {
    return <div style={{ width: "100vw", height: "100vh", background: surfaceBg }} />;
  }

  // Incoming Manual Consent Pill inside top-right Host Guard (both Expanded & Collapsed Pill modes!)
  if (pendingReq) {
    const secLeft = Math.max(1, Math.ceil((pendingReq.expires_at_ms - nowMs) / 1000));
    const busy = resolvingId === pendingReq.request_id;
    const toggleConsentPill = (nextCollapsed: boolean) => {
      setCollapsed(nextCollapsed);
    };

    if (collapsed) {
      return (
        <div
          onPointerDown={handleDragPointerDown}
          onPointerMove={handleDragPointerMove}
          onPointerUp={handleDragPointerUp}
          onPointerCancel={handleDragPointerUp}
          style={{
            width: "100vw",
            height: "100vh",
            boxSizing: "border-box",
            background: surfaceBg,
            border: "1px solid rgba(245, 158, 11, 0.55)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            padding: "0 6px 0 0",
            gap: 6,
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
              gap: 6,
              minWidth: 0,
              flex: 1,
            }}
          >
            <span
              aria-hidden="true"
              style={{
                width: 4,
                height: "100%",
                background: "linear-gradient(180deg, #f59e0b 0%, var(--accent, #2563eb) 100%)",
                flexShrink: 0,
              }}
            />
            <span
              style={{
                fontSize: 11.5,
                fontWeight: 700,
                color: textStrong,
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
              title={`${pendingReq.client_name} (${pendingReq.client_platform})`}
            >
              {pendingReq.client_name}
            </span>
            <span
              style={{
                fontSize: 10,
                fontWeight: 600,
                padding: "1px 5px",
                borderRadius: 4,
                background: subtleBtnBg,
                color: textSecondary,
                flexShrink: 0,
              }}
            >
              {pendingReq.client_platform}
            </span>
            <span
              style={{
                fontSize: 11,
                fontWeight: 700,
                color: "#f59e0b",
                fontVariantNumeric: "tabular-nums",
                flexShrink: 0,
              }}
            >
              {secLeft}s
            </span>
            {extraPendingCount > 0 && (
              <span
                style={{
                  fontSize: 10,
                  fontWeight: 700,
                  color: accentText,
                  flexShrink: 0,
                }}
              >
                {t("kuku.guardConsentQueueMore", { count: extraPendingCount })}
              </span>
            )}
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
            <button
              type="button"
              disabled={busy}
              onClick={() => handleResolveApproval(pendingReq.request_id, true)}
              style={{
                border: "none",
                borderRadius: 5,
                background: "linear-gradient(135deg, #10b981 0%, #059669 100%)",
                color: "#ffffff",
                fontSize: 11,
                fontWeight: 700,
                height: 24,
                padding: "0 8px",
                cursor: busy ? "default" : "pointer",
              }}
            >
              {t("kuku.guardApproveShort")}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => handleResolveApproval(pendingReq.request_id, false)}
              style={{
                border: "1px solid rgba(220, 38, 38, 0.35)",
                borderRadius: 5,
                background: isDark ? "rgba(220, 38, 38, 0.22)" : "#fef2f2",
                color: isDark ? "#fca5a5" : "#dc2626",
                fontSize: 11,
                fontWeight: 600,
                height: 24,
                padding: "0 8px",
                cursor: busy ? "default" : "pointer",
              }}
            >
              {t("kuku.guardRejectShort")}
            </button>
            <button
              type="button"
              title={t("kuku.guardExpandBtn")}
              onClick={() => toggleConsentPill(false)}
              style={{
                border: `1px solid ${subtleBtnBorder}`,
                borderRadius: 5,
                background: subtleBtnBg,
                color: subtleBtnText,
                fontSize: 10.5,
                fontWeight: 600,
                height: 24,
                padding: "0 6px",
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
        onPointerDown={handleDragPointerDown}
        onPointerMove={handleDragPointerMove}
        onPointerUp={handleDragPointerUp}
        onPointerCancel={handleDragPointerUp}
        style={{
          width: "100vw",
          height: "100vh",
          boxSizing: "border-box",
          background: surfaceBg,
          border: "1px solid rgba(99, 102, 241, 0.52)",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "0 8px 0 0",
          gap: 8,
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
            gap: 9,
            minWidth: 0,
            flex: 1,
          }}
        >
          <span
            aria-hidden="true"
            style={{
              width: 4,
              height: "100%",
              background: "linear-gradient(180deg, #f59e0b 0%, var(--accent, #2563eb) 100%)",
              flexShrink: 0,
            }}
          />
          <div style={{ display: "flex", flexDirection: "column", minWidth: 0, flex: 1, gap: 2 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 5,
                fontSize: 12,
                fontWeight: 700,
                color: textStrong,
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
                {t("kuku.guardConsentTitle", {
                  name: pendingReq.client_name,
                  os: pendingReq.client_platform,
                })}
              </span>
              {extraPendingCount > 0 && (
                <span
                  style={{
                    fontSize: 10,
                    fontWeight: 700,
                    padding: "1px 5px",
                    borderRadius: 999,
                    background: "rgba(245, 158, 11, 0.18)",
                    color: "#f59e0b",
                    flexShrink: 0,
                  }}
                >
                  {t("kuku.guardConsentQueueMore", { count: extraPendingCount })}
                </span>
              )}
            </div>
            <div
              style={{
                fontSize: 11,
                color: accentText,
                fontVariantNumeric: "tabular-nums",
                whiteSpace: "nowrap",
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {t("kuku.guardConsentCountdown", { sec: secLeft })}
            </div>
          </div>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 5, flexShrink: 0 }}>
          <button
            type="button"
            disabled={busy}
            onClick={() => handleResolveApproval(pendingReq.request_id, true)}
            style={{
              border: "none",
              borderRadius: 6,
              background: "linear-gradient(135deg, #10b981 0%, #059669 100%)",
              color: "#ffffff",
              fontSize: 11.5,
              fontWeight: 700,
              height: 26,
              padding: "0 11px",
              cursor: busy ? "default" : "pointer",
            }}
          >
            {t("kuku.guardApproveBtn")}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => handleResolveApproval(pendingReq.request_id, false)}
            style={{
              border: "1px solid rgba(220, 38, 38, 0.35)",
              borderRadius: 6,
              background: isDark ? "rgba(220, 38, 38, 0.22)" : "#fef2f2",
              color: isDark ? "#fca5a5" : "#dc2626",
              fontSize: 11.5,
              fontWeight: 600,
              height: 26,
              padding: "0 10px",
              cursor: busy ? "default" : "pointer",
            }}
          >
            {t("kuku.guardRejectBtn")}
          </button>
          <button
            type="button"
            title={t("kuku.guardCollapseBtn")}
            onClick={() => toggleConsentPill(true)}
            style={{
              border: "none",
              borderRadius: 5,
              background: "transparent",
              color: textSecondary,
              fontSize: 13,
              width: 20,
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

  const elapsed = formatElapsedClock(primary.connected_at_ms, nowMs);
  const actText = stripLeadingEmoji(formatControllerActivityText(t, primary));
  const primaryTransport = resolveIncomingControllerTransport(t, primary);

  if (collapsed) {
    return (
      <div
        onPointerDown={handleDragPointerDown}
        onPointerMove={handleDragPointerMove}
        onPointerUp={handleDragPointerUp}
        onPointerCancel={handleDragPointerUp}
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
              background: "var(--accent-btn-grad, #2563eb)",
              flexShrink: 0,
            }}
          />
          <span
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              background: "var(--accent, #2563eb)",
              boxShadow: "0 0 0 2px var(--accent-soft, rgba(37, 99, 235, 0.2))",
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
          <span className={`kr-pro-transport-chip ${primaryTransport.tone}`}>
            {primaryTransport.label}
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
      onPointerDown={handleDragPointerDown}
      onPointerMove={handleDragPointerMove}
      onPointerUp={handleDragPointerUp}
      onPointerCancel={handleDragPointerUp}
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
            background: "var(--accent-btn-grad, #2563eb)",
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
              ? "var(--accent-soft, rgba(37, 99, 235, 0.18))"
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
            <span className={`kr-pro-transport-chip ${primaryTransport.tone}`}>
              {primaryTransport.label}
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
 * In-app live security & manual-consent banner displayed inside `KuKu Remote` on Desktop and
 * Mobile whenever this device is actively being controlled or has an incoming consent request.
 */
export function InAppHostGuardStrip({
  t,
  controllers,
  pendingApproval = null,
  pendingApprovals,
  onResolveApproval,
  floatingTopRight = false,
  onDisconnectActive,
  onStopHosting,
}: {
  t: TranslateFn;
  controllers: ActiveControllerSessionView[];
  pendingApproval?: PendingControlApprovalView | null;
  pendingApprovals?: PendingControlApprovalView[];
  onResolveApproval?: (requestId: string, approved: boolean, trustDevice: boolean) => void;
  floatingTopRight?: boolean;
  onDisconnectActive: () => void;
  onStopHosting: () => void;
}) {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [collapsed, setCollapsed] = useState(false);

  const activeList = collectActivePendingApprovals(pendingApproval, pendingApprovals, nowMs);
  const activePending = activeList[0] ?? null;
  const extraPendingCount = Math.max(0, activeList.length - 1);

  useEffect(() => {
    const hasAnyPending = Boolean(pendingApproval || (pendingApprovals && pendingApprovals.length > 0));
    if (controllers.length === 0 && !hasAnyPending) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => {
      if (typeof document !== "undefined" && document.hidden) return;
      setNowMs(Date.now());
    }, 1000);
    return () => window.clearInterval(timer);
  }, [
    controllers.length,
    pendingApproval?.request_id,
    pendingApproval?.expires_at_ms,
    pendingApprovals?.length,
  ]);

  const primary = controllers[0];
  if (!primary && !activePending) return null;

  const containerStyle: React.CSSProperties = floatingTopRight
    ? {
        position: "fixed",
        top: 14,
        right: 16,
        zIndex: 88,
        maxWidth: collapsed ? "min(380px, calc(100vw - 28px))" : "min(440px, calc(100vw - 32px))",
        padding: collapsed ? "6px 9px" : "9px 12px",
        borderRadius: collapsed ? 999 : 10,
        background: "var(--bg-elevated)",
        border: activePending
          ? "1px solid rgba(245, 158, 11, 0.5)"
          : "1px solid var(--accent-border)",
        borderLeft: collapsed
          ? undefined
          : activePending
          ? "3.5px solid #f59e0b"
          : "3.5px solid var(--accent, #2563eb)",
        boxShadow: "var(--shadow-lg)",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: collapsed ? 7 : 10,
        flexWrap: collapsed ? "nowrap" : "wrap",
      }
    : {
        margin: "8px 14px 0",
        padding: collapsed ? "6px 10px" : "8px 12px",
        borderRadius: collapsed ? 999 : 8,
        background: "var(--accent-soft, rgba(37, 99, 235, 0.08))",
        border: activePending
          ? "1px solid rgba(245, 158, 11, 0.45)"
          : "1px solid var(--accent-border, rgba(37, 99, 235, 0.28))",
        borderLeft: collapsed
          ? undefined
          : activePending
          ? "3px solid #f59e0b"
          : "3px solid var(--accent, #2563eb)",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: collapsed ? 7 : 10,
        flexWrap: collapsed ? "nowrap" : "wrap",
      };

  if (activePending) {
    const secLeft = Math.max(1, Math.ceil((activePending.expires_at_ms - nowMs) / 1000));
    if (collapsed) {
      return (
        <div style={containerStyle}>
          <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, flex: 1 }}>
            <span
              style={{
                width: 7,
                height: 7,
                borderRadius: 999,
                background: "#f59e0b",
                boxShadow: "0 0 0 2px rgba(245, 158, 11, 0.25)",
                flexShrink: 0,
              }}
            />
            <span
              style={{
                fontSize: 12,
                fontWeight: 700,
                color: "var(--text-strong)",
                overflow: "hidden",
                textOverflow: "ellipsis",
                whiteSpace: "nowrap",
              }}
              title={`${activePending.client_name} (${activePending.client_platform})`}
            >
              {activePending.client_name}
            </span>
            <span
              style={{
                fontSize: 10.5,
                fontWeight: 600,
                padding: "1px 5px",
                borderRadius: 999,
                background: "var(--bg-subbox)",
                color: "var(--text-secondary)",
                flexShrink: 0,
              }}
            >
              {activePending.client_platform}
            </span>
            <span
              style={{
                fontSize: 11.5,
                fontWeight: 700,
                color: "#f59e0b",
                fontVariantNumeric: "tabular-nums",
                flexShrink: 0,
              }}
            >
              {secLeft}s
            </span>
          </div>
          <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
            <button
              type="button"
              className="kr-btn primary"
              style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11, borderRadius: 999 }}
              onClick={() => onResolveApproval?.(activePending.request_id, true, true)}
            >
              {t("kuku.guardApproveShort")}
            </button>
            <button
              type="button"
              className="kr-btn danger"
              style={{ height: 24, minHeight: 24, padding: "0 8px", fontSize: 11, borderRadius: 999 }}
              onClick={() => onResolveApproval?.(activePending.request_id, false, false)}
            >
              {t("kuku.guardRejectShort")}
            </button>
            <button
              type="button"
              className="kr-btn"
              title={t("kuku.guardExpandBtn")}
              style={{ height: 24, minHeight: 24, padding: "0 7px", fontSize: 10.5, borderRadius: 999 }}
              onClick={() => setCollapsed(false)}
            >
              {t("kuku.guardExpandBtn")}
            </button>
          </div>
        </div>
      );
    }

    return (
      <div style={containerStyle}>
        <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0, flex: 1 }}>
          <span
            style={{
              width: 8,
              height: 8,
              borderRadius: 999,
              background: "#f59e0b",
              boxShadow: "0 0 0 2px rgba(245, 158, 11, 0.25)",
              flexShrink: 0,
            }}
          />
          <div style={{ minWidth: 0, flex: 1 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                fontSize: 12.5,
                fontWeight: 700,
                color: "var(--text-strong)",
              }}
            >
              <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {t("kuku.guardConsentTitle", {
                  name: activePending.client_name,
                  os: activePending.client_platform,
                })}
              </span>
              {extraPendingCount > 0 && (
                <span
                  style={{
                    fontSize: 10.5,
                    fontWeight: 700,
                    padding: "1px 6px",
                    borderRadius: 999,
                    background: "rgba(245, 158, 11, 0.16)",
                    color: "#f59e0b",
                    flexShrink: 0,
                  }}
                >
                  {t("kuku.guardConsentQueueMore", { count: extraPendingCount })}
                </span>
              )}
            </div>
            <div
              style={{
                fontSize: 11.5,
                color: "var(--accent-text)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {t("kuku.guardConsentCountdown", { sec: secLeft })}
            </div>
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          <button
            type="button"
            className="kr-btn primary"
            style={{ height: 28, minHeight: 28, padding: "0 11px", fontSize: 11.5 }}
            onClick={() => onResolveApproval?.(activePending.request_id, true, true)}
          >
            {t("kuku.guardApproveBtn")}
          </button>
          <button
            type="button"
            className="kr-btn danger"
            style={{ height: 28, minHeight: 28, padding: "0 10px", fontSize: 11.5 }}
            onClick={() => onResolveApproval?.(activePending.request_id, false, false)}
          >
            {t("kuku.guardRejectBtn")}
          </button>
          <button
            type="button"
            className="kr-btn"
            title={t("kuku.guardCollapseBtn")}
            style={{ height: 28, minHeight: 28, width: 26, padding: 0, fontSize: 13 }}
            onClick={() => setCollapsed(true)}
          >
            –
          </button>
        </div>
      </div>
    );
  }

  if (!primary) return null;

  const elapsed = formatElapsedClock(primary.connected_at_ms, nowMs);
  const actText = stripLeadingEmoji(formatControllerActivityText(t, primary));
  const primaryTransport = resolveIncomingControllerTransport(t, primary);

  if (collapsed) {
    return (
      <div style={containerStyle}>
        <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
          <span
            style={{
              width: 7,
              height: 7,
              borderRadius: 999,
              background: "var(--accent, #2563eb)",
              boxShadow: "0 0 0 2px var(--accent-soft, rgba(37, 99, 235, 0.2))",
              flexShrink: 0,
            }}
          />
          <span
            style={{
              fontSize: 12,
              fontWeight: 600,
              color: "var(--text-strong)",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              maxWidth: 140,
            }}
          >
            {primary.client_name}
          </span>
          <span
            style={{
              fontSize: 11.5,
              fontWeight: 600,
              color: "var(--text-secondary)",
              fontVariantNumeric: "tabular-nums",
              flexShrink: 0,
            }}
          >
            {elapsed}
          </span>
          <span className={`kr-pro-transport-chip ${primaryTransport.tone}`}>
            {primaryTransport.label}
          </span>
        </div>
        <button
          type="button"
          className="kr-btn"
          style={{ height: 24, minHeight: 24, padding: "0 9px", fontSize: 11, borderRadius: 999 }}
          onClick={() => setCollapsed(false)}
        >
          {t("kuku.guardExpandBtn")}
        </button>
      </div>
    );
  }

  return (
    <div style={containerStyle}>
      <div style={{ display: "flex", alignItems: "center", gap: 9, minWidth: 0, flex: 1 }}>
        <span
          style={{
            width: 8,
            height: 8,
            borderRadius: 999,
            background: "var(--accent, #2563eb)",
            boxShadow: "0 0 0 2px var(--accent-soft, rgba(37, 99, 235, 0.2))",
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
            </span>{" "}
            <span className={`kr-pro-transport-chip ${primaryTransport.tone}`}>
              {primaryTransport.label}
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
        <button
          type="button"
          className="kr-btn"
          title={t("kuku.guardCollapseBtn")}
          style={{ height: 28, minHeight: 28, width: 26, padding: 0, fontSize: 13 }}
          onClick={() => setCollapsed(true)}
        >
          –
        </button>
      </div>
    </div>
  );
}
