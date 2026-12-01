import { useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { remoteApi } from "../api/remote";
import type { LocalCrashPendingReport } from "../types/remote";

interface CrashReportDialogProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  standalone?: boolean;
  report?: LocalCrashPendingReport | null;
  onResolved?: () => void;
}

export function CrashReportDialog({
  t,
  standalone = false,
  report: propReport,
  onResolved,
}: CrashReportDialogProps) {
  const [loadedReport, setLoadedReport] = useState<LocalCrashPendingReport | null>(
    propReport ?? null
  );
  const [includeEnv, setIncludeEnv] = useState<boolean>(false);
  const [includeBreadcrumbs, setIncludeBreadcrumbs] = useState<boolean>(false);
  const [userNote, setUserNote] = useState<string>("");
  const [submitting, setSubmitting] = useState<boolean>(false);
  const [statusMsg, setStatusMsg] = useState<string>("");
  const [doneReceipt, setDoneReceipt] = useState<string | null>(null);

  useEffect(() => {
    if (propReport !== undefined) {
      setLoadedReport(propReport);
      return;
    }
    remoteApi
      .getPendingCrashReport()
      .then((rep) => {
        if (rep) setLoadedReport(rep);
      })
      .catch(() => {});
  }, [propReport]);

  const activeReport = propReport !== undefined ? propReport : loadedReport;

  useEffect(() => {
    if (!standalone) return;
    const title = t("crash.windowTitle");
    if (typeof document !== "undefined") {
      document.title = title;
    }
    void getCurrentWindow()
      .setTitle(title)
      .catch(() => {});
  }, [standalone, t]);

  const envSummaryLine = useMemo(() => {
    if (!activeReport) return "";
    const env = activeReport.env_preview;
    const parts = [
      env.os_version || env.os_platform,
      env.cpu_arch,
      env.cpu_brand ?? "",
      env.memory_gb ? t("crash.ramUnit", { gb: env.memory_gb }) : "",
      env.locale ?? "",
    ].filter(Boolean);
    return parts.join(" · ");
  }, [activeReport, t]);

  if (!activeReport && !standalone) {
    return null;
  }

  const handleAction = async (mode: "submit_relaunch" | "submit_only" | "relaunch_only" | "dismiss") => {
    if (!activeReport || submitting) return;
    setSubmitting(true);
    setStatusMsg("");
    try {
      if (mode === "dismiss" || mode === "relaunch_only") {
        await remoteApi.dismissPendingCrashReport(
          activeReport.report_id,
          mode === "relaunch_only"
        );
        setLoadedReport(null);
        onResolved?.();
        return;
      }

      const consented: string[] = [];
      if (includeEnv) consented.push("environment");
      if (includeBreadcrumbs && activeReport.breadcrumbs_scrubbed.length > 0) {
        consented.push("breadcrumbs");
      }
      if (userNote.trim().length > 0) {
        consented.push("user_note");
      }

      const res = await remoteApi.submitAnonymousCrashReport(
        activeReport.report_id,
        consented,
        userNote.trim() || null,
        mode === "submit_relaunch"
      );
      setDoneReceipt(`${res.crash_id} (${res.fingerprint})`);
      setTimeout(() => {
        setLoadedReport(null);
        onResolved?.();
      }, 900);
    } catch (err) {
      const raw = String(err);
      if (raw.includes("ERR_CRASH_REPORT_NOT_FOUND")) {
        setStatusMsg(t("crash.noPendingReport"));
      } else {
        setStatusMsg(t("crash.submitFailed", { reason: raw }));
      }
    } finally {
      setSubmitting(false);
    }
  };

  const cardContent = !activeReport ? (
    <div
      style={{
        padding: 28,
        textAlign: "center",
        color: "var(--text-secondary)",
        fontSize: 13,
      }}
    >
      {t("crash.noPendingReport")}
    </div>
  ) : (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 14,
        padding: standalone ? "20px 22px" : "22px 24px",
        maxHeight: standalone ? "100vh" : "88vh",
        overflowY: "auto",
      }}
    >
      <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
        <div>
          <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <span
              style={{
                display: "inline-flex",
                alignItems: "center",
                padding: "2px 8px",
                borderRadius: 999,
                fontSize: 11,
                fontWeight: 700,
                background: "rgba(239, 68, 68, 0.16)",
                color: "#ef4444",
                border: "1px solid rgba(239, 68, 68, 0.35)",
              }}
            >
              {t("crash.badge")}
            </span>
            <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
              api.kukuvm.com · {t("crash.anonymousBadge")}
            </span>
          </div>
          <h2 style={{ margin: "8px 0 4px", fontSize: 17, fontWeight: 800, color: "var(--text-strong)" }}>
            {t("crash.title")}
          </h2>
          <div style={{ fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.55 }}>
            {t("crash.subtitle")}
          </div>
        </div>
      </div>

      {/* Anonymous Error Digest */}
      <div
        style={{
          padding: "11px 13px",
          borderRadius: 10,
          background: "var(--bg-elevated)",
          border: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          gap: 6,
        }}
      >
        <div style={{ display: "flex", justifyContent: "space-between", fontSize: 12, fontWeight: 700 }}>
          <span>
            {activeReport.product} · v{activeReport.app_version}
          </span>
          <span style={{ color: "var(--text-muted)", fontWeight: 500 }}>
            {activeReport.signal_or_code ?? activeReport.crash_kind} ·{" "}
            {t("crash.uptimeLabel", { secs: activeReport.uptime_secs })}
          </span>
        </div>
        <div
          style={{
            fontSize: 12,
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
            color: "var(--text-primary)",
            background: "rgba(0,0,0,0.16)",
            padding: "8px 10px",
            borderRadius: 7,
            maxHeight: 92,
            overflowY: "auto",
            wordBreak: "break-word",
            whiteSpace: "pre-wrap",
          }}
        >
          {activeReport.error_summary}
          {activeReport.location ? `\n@ ${activeReport.location}` : ""}
        </div>
        <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
          {t("crash.zeroPiiPromise")}
        </div>
      </div>

      {/* Optional User Privacy & Environment Consent Controls */}
      <div
        style={{
          padding: "11px 13px",
          borderRadius: 10,
          background: "var(--bg-elevated)",
          border: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          gap: 10,
        }}
      >
        <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-strong)" }}>
          {t("crash.optionalSectionTitle")}
        </div>

        <label
          style={{
            display: "flex",
            alignItems: "flex-start",
            gap: 8,
            cursor: "pointer",
            fontSize: 12,
            lineHeight: 1.45,
          }}
        >
          <input
            type="checkbox"
            checked={includeEnv}
            onChange={(e) => setIncludeEnv(e.target.checked)}
            style={{ marginTop: 2 }}
          />
          <div style={{ minWidth: 0 }}>
            <div style={{ fontWeight: 600, color: "var(--text-primary)" }}>
              {t("crash.optIncludeEnvLabel")}
            </div>
            <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2 }}>
              {envSummaryLine || activeReport.env_preview.os_platform}
            </div>
          </div>
        </label>

        {activeReport.breadcrumbs_scrubbed.length > 0 && (
          <label
            style={{
              display: "flex",
              alignItems: "flex-start",
              gap: 8,
              cursor: "pointer",
              fontSize: 12,
              lineHeight: 1.45,
            }}
          >
            <input
              type="checkbox"
              checked={includeBreadcrumbs}
              onChange={(e) => setIncludeBreadcrumbs(e.target.checked)}
              style={{ marginTop: 2 }}
            />
            <div style={{ minWidth: 0 }}>
              <div style={{ fontWeight: 600, color: "var(--text-primary)" }}>
                {t("crash.optIncludeBreadcrumbsLabel")}
              </div>
              <div style={{ fontSize: 11, color: "var(--text-muted)", marginTop: 2 }}>
                {activeReport.breadcrumbs_scrubbed.slice(-2).join(" -> ")}
              </div>
            </div>
          </label>
        )}

        <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
          <span style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
            {t("crash.optNoteLabel")}
          </span>
          <textarea
            className="kr-input"
            rows={2}
            value={userNote}
            onChange={(e) => setUserNote(e.target.value)}
            placeholder={t("crash.optNotePlaceholder")}
            style={{ resize: "vertical", minHeight: 50, fontSize: 12 }}
          />
        </div>
      </div>

      {doneReceipt && (
        <div
          style={{
            padding: "8px 11px",
            borderRadius: 8,
            background: "rgba(16, 185, 129, 0.14)",
            border: "1px solid rgba(16, 185, 129, 0.35)",
            color: "#10b981",
            fontSize: 12,
            fontWeight: 600,
          }}
        >
          {t("crash.submittedToast", { id: doneReceipt })}
        </div>
      )}

      {statusMsg && (
        <div
          style={{
            padding: "8px 11px",
            borderRadius: 8,
            background: "rgba(239, 68, 68, 0.14)",
            border: "1px solid rgba(239, 68, 68, 0.35)",
            color: "#ef4444",
            fontSize: 12,
          }}
        >
          {statusMsg}
        </div>
      )}

      <div style={{ display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end", marginTop: 2 }}>
        <button
          type="button"
          className="kr-btn"
          disabled={submitting}
          onClick={() => void handleAction("dismiss")}
        >
          {t("crash.btnDismiss")}
        </button>
        {standalone && (
          <button
            type="button"
            className="kr-btn"
            disabled={submitting}
            onClick={() => void handleAction("relaunch_only")}
          >
            {t("crash.btnRelaunchOnly")}
          </button>
        )}
        <button
          type="button"
          className="kr-btn"
          disabled={submitting}
          onClick={() => void handleAction("submit_only")}
        >
          {submitting ? t("crash.btnSubmitting") : t("crash.btnSubmitOnly")}
        </button>
        {standalone && (
          <button
            type="button"
            className="kr-btn primary"
            disabled={submitting}
            onClick={() => void handleAction("submit_relaunch")}
          >
            {submitting ? t("crash.btnSubmitting") : t("crash.btnSubmitAndRelaunch")}
          </button>
        )}
      </div>
    </div>
  );

  if (standalone) {
    return (
      <div
        className="kr-shell"
        style={{
          minHeight: "100vh",
          background: "var(--bg-surface, #141622)",
          color: "var(--text-primary, #f1f5f9)",
          display: "flex",
          flexDirection: "column",
        }}
      >
        {cardContent}
      </div>
    );
  }

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 9950,
        background: "rgba(8, 10, 18, 0.72)",
        backdropFilter: "blur(6px)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 16,
      }}
    >
      <div
        className="kr-card"
        style={{
          width: "min(540px, 96vw)",
          background: "var(--bg-surface, #161826)",
          border: "1px solid var(--border-strong, rgba(255,255,255,0.14))",
          borderRadius: 16,
          boxShadow: "0 24px 64px rgba(0, 0, 0, 0.55)",
          padding: 0,
          overflow: "hidden",
        }}
      >
        {cardContent}
      </div>
    </div>
  );
}
