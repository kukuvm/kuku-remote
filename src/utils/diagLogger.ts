import { invoke } from "@tauri-apps/api/core";

export type FrontendDiagLevel = "info" | "warn" | "error";

const recentDedup = new Map<string, number>();
let windowStartMs = 0;
let windowSentCount = 0;
let globalHooksInstalled = false;

const DEDUP_WINDOW_MS = 3_000;
const MAX_IPC_PER_SEC = 8;

/**
 * Throttled, zero-overhead frontend diagnostic logger bridged into the Rust auto-rotating
 * diagnostic ring (`kuku-diag.log` + Android `logcat -s KuKuDiag` + Feedback attachment).
 */
export function logDiag(level: FrontendDiagLevel, category: string, message: string): void {
  const cleanMsg = message.trim();
  if (!cleanMsg) return;

  const now = Date.now();
  const dedupKey = `${level}|${category}|${cleanMsg}`;
  const lastAt = recentDedup.get(dedupKey);
  if (lastAt !== undefined && now - lastAt < DEDUP_WINDOW_MS) {
    return;
  }
  recentDedup.set(dedupKey, now);
  if (recentDedup.size > 96) {
    for (const [k, ts] of recentDedup) {
      if (now - ts >= DEDUP_WINDOW_MS) {
        recentDedup.delete(k);
      }
    }
  }

  if (now - windowStartMs >= 1_000) {
    windowStartMs = now;
    windowSentCount = 0;
  }
  if (windowSentCount >= MAX_IPC_PER_SEC && level !== "error") {
    return;
  }
  windowSentCount += 1;

  void invoke("record_diagnostic_event", {
    level,
    category,
    message: cleanMsg.slice(0, 480),
  }).catch(() => {});
}

export function installGlobalFrontendDiagHooks(): void {
  if (globalHooksInstalled || typeof window === "undefined") return;
  globalHooksInstalled = true;

  window.addEventListener("error", (ev) => {
    const rawMsg = ev.message || (ev.error instanceof Error ? ev.error.message : "window error");
    if (
      rawMsg === "ResizeObserver loop completed with undelivered notifications." ||
      rawMsg === "ResizeObserver loop limit exceeded"
    ) {
      return;
    }
    const loc = ev.filename ? `${ev.filename.split("/").pop()}:${ev.lineno}:${ev.colno}` : "";
    const stackLine =
      !ev.filename && ev.error instanceof Error && ev.error.stack
        ? ` | ${ev.error.stack.split("\n")[0]?.slice(0, 120) ?? ""}`
        : "";
    logDiag("error", "webview.error", loc ? `${rawMsg} (${loc})` : `${rawMsg}${stackLine}`);
  });

  window.addEventListener("unhandledrejection", (ev) => {
    const reason = ev.reason instanceof Error ? ev.reason.message : String(ev.reason ?? "unknown");
    logDiag("warn", "webview.rejection", reason);
  });
}
