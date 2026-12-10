import React, { useEffect, useMemo, useRef, useState } from "react";
import { remoteApi } from "../api/remote";
import { AppUpdateCard } from "./UpdateAndAnnouncementCenter";
import type {
  BuildFlavorInfo,
  CloudFeedbackLookupTicket,
  CloudFeedbackStatusItem,
  DiagnosticLogSnapshot,
  FeedbackScreenshotUpload,
  FeedbackSystemDiagnostics,
  PublicChangelogEntry,
} from "../types/remote";

const LOCAL_TICKETS_KEY = "kuku_remote_feedback_tickets_v1";

function loadSavedTickets(): CloudFeedbackLookupTicket[] {
  try {
    const raw = window.localStorage.getItem(LOCAL_TICKETS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (it) =>
          it &&
          typeof it.feedback_id === "string" &&
          typeof it.lookup_token === "string" &&
          it.feedback_id.length > 0 &&
          it.lookup_token.length > 0
      )
      .slice(0, 30);
  } catch {
    return [];
  }
}

function saveTicket(ticket: CloudFeedbackLookupTicket): CloudFeedbackLookupTicket[] {
  const cur = loadSavedTickets().filter((x) => x.feedback_id !== ticket.feedback_id);
  const next = [ticket, ...cur].slice(0, 30);
  try {
    window.localStorage.setItem(LOCAL_TICKETS_KEY, JSON.stringify(next));
  } catch {
    // ignore storage quota errors
  }
  return next;
}

function detectLocalSystemPreview(flavorInfo: BuildFlavorInfo | null): FeedbackSystemDiagnostics {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  let osVer = flavorInfo?.os_platform ?? "unknown";
  if (/Mac OS X ([0-9_]+)/i.test(ua)) {
    osVer = `macOS ${RegExp.$1.replace(/_/g, ".")}`;
  } else if (/Windows NT ([0-9.]+)/i.test(ua)) {
    osVer = `Windows NT ${RegExp.$1}`;
  } else if (/Android ([0-9.]+)/i.test(ua)) {
    osVer = `Android ${RegExp.$1}`;
  } else if (/OS ([0-9_]+) like Mac OS X/i.test(ua)) {
    osVer = `iOS ${RegExp.$1.replace(/_/g, ".")}`;
  } else if (/Linux/i.test(ua)) {
    osVer = "Linux";
  }
  const scr =
    typeof window !== "undefined" && window.screen
      ? `${window.screen.width}×${window.screen.height} @${window.devicePixelRatio || 1}x`
      : null;
  const mem =
    typeof navigator !== "undefined" && "deviceMemory" in navigator
      ? Number((navigator as unknown as { deviceMemory?: number }).deviceMemory) || null
      : null;

  return {
    os_platform: flavorInfo?.os_platform ?? "desktop",
    os_version: osVer,
    cpu_arch: /arm64|aarch64/i.test(ua) || (flavorInfo?.os_platform ?? "").includes("arm64") ? "arm64" : "x64",
    memory_gb: mem,
    screen_info: scr,
    extra_summary: flavorInfo?.flavor ? `edition=${flavorInfo.flavor}` : null,
  };
}

interface AboutAndFeedbackModalProps {
  open: boolean;
  initialTab?: "about" | "feedback" | "history";
  initialCategory?: string;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  language: string;
  flavorInfo: BuildFlavorInfo | null;
  accountEmail?: string | null;
  onShowToast: (msg: string) => void;
  hasActiveRemoteSession?: boolean;
}

export function AboutAndFeedbackModal(props: AboutAndFeedbackModalProps) {
  const {
    open,
    initialTab = "about",
    initialCategory,
    onClose,
    t,
    language,
    flavorInfo,
    accountEmail,
    onShowToast,
    hasActiveRemoteSession = false,
  } = props;

  const [tab, setTab] = useState<"about" | "feedback" | "history">(initialTab);
  const [remoteChangelogs, setRemoteChangelogs] = useState<PublicChangelogEntry[] | null>(null);
  const changelogs = useMemo<PublicChangelogEntry[]>(() => {
    if (remoteChangelogs && remoteChangelogs.length > 0) return remoteChangelogs;
    const t018 = t("app.cl018Title");
    const i018 = [t("app.cl018Item1"), t("app.cl018Item2"), t("app.cl018Item3"), t("app.cl018Item4")];
    const t017 = t("app.cl017Title");
    const i017 = [t("app.cl017Item1"), t("app.cl017Item2")];
    return [
      {
        version: flavorInfo?.app_version ?? "0.1.8.0021",
        date: "2026-12-01",
        product: "all",
        title_zh: t018,
        title_en: t018,
        items_zh: i018,
        items_en: i018,
      },
      {
        version: "0.1.7",
        date: "2026-11-22",
        product: "all",
        title_zh: t017,
        title_en: t017,
        items_zh: i017,
        items_en: i017,
      },
    ];
  }, [remoteChangelogs, flavorInfo?.app_version, t]);
  const [tickets, setTickets] = useState<CloudFeedbackLookupTicket[]>(() => loadSavedTickets());
  const [historyItems, setHistoryItems] = useState<CloudFeedbackStatusItem[]>([]);
  const [historyLoading, setHistoryLoading] = useState(false);

  const [category, setCategory] = useState("bug");
  const [description, setDescription] = useState("");
  const [screenshots, setScreenshots] = useState<FeedbackScreenshotUpload[]>([]);
  const [consentVersion, setConsentVersion] = useState(true);
  const [consentSystem, setConsentSystem] = useState(false);
  const [consentLogs, setConsentLogs] = useState(true);
  const [consentEmail, setConsentEmail] = useState(false);
  const [contactEmail, setContactEmail] = useState(accountEmail ?? "");
  const [submitting, setSubmitting] = useState(false);
  const [logSnapshot, setLogSnapshot] = useState<DiagnosticLogSnapshot | null>(null);
  const [showLogPreview, setShowLogPreview] = useState(false);
  const [logWarnOnly, setLogWarnOnly] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const appVersion = flavorInfo?.app_version ?? "0.1.8.0010";
  const isZh = language.toLowerCase().startsWith("zh");
  const sysPreview = useMemo(() => detectLocalSystemPreview(flavorInfo), [flavorInfo]);
  const sysPreviewText = useMemo(() => {
    const parts = [sysPreview.os_platform, sysPreview.os_version, sysPreview.cpu_arch];
    if (sysPreview.screen_info) parts.push(sysPreview.screen_info);
    if (sysPreview.extra_summary) parts.push(sysPreview.extra_summary);
    return parts.filter(Boolean).join(" · ");
  }, [sysPreview]);

  const refreshDiagSnapshot = async (warnOnly = logWarnOnly) => {
    try {
      const snap = await remoteApi.getDiagnosticLogSnapshot(250, warnOnly);
      setLogSnapshot(snap);
    } catch {
      // ignore in browser preview without Tauri runtime
    }
  };

  useEffect(() => {
    if (!open) return;
    setTab(initialTab);
    if (initialCategory) {
      setCategory(initialCategory);
      if (initialCategory === "bug" || initialCategory === "connection" || initialCategory === "performance") {
        setConsentLogs(true);
      }
    }
    if (accountEmail && !contactEmail) {
      setContactEmail(accountEmail);
    }
    remoteApi
      .fetchAppChangelogs()
      .then((list) => {
        if (Array.isArray(list) && list.length > 0) {
          setRemoteChangelogs(list);
        }
      })
      .catch(() => {});
  }, [open, initialTab, initialCategory, accountEmail]);

  useEffect(() => {
    if (open && (tab === "about" || tab === "feedback")) {
      void refreshDiagSnapshot(logWarnOnly);
    }
  }, [open, tab, logWarnOnly]);

  const refreshHistory = async (tkList = tickets) => {
    if (tkList.length === 0) {
      setHistoryItems([]);
      return;
    }
    setHistoryLoading(true);
    try {
      const res = await remoteApi.lookupAppFeedbackTickets(tkList);
      setHistoryItems(res);
    } catch {
      // ignore offline error
    } finally {
      setHistoryLoading(false);
    }
  };

  useEffect(() => {
    if (open && tab === "history") {
      void refreshHistory();
    }
  }, [open, tab]);

  if (!open) return null;

  const appendImageFile = (file: File) => {
    if (screenshots.length >= 3) return;
    if (file.size > 5 * 1024 * 1024) {
      onShowToast(t("app.fbImageTooLargeToast"));
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = typeof reader.result === "string" ? reader.result : "";
      if (!dataUrl) return;
      setScreenshots((prev) =>
        prev.length >= 3
          ? prev
          : [
              ...prev,
              {
                file_name: file.name || `screenshot_${prev.length + 1}.png`,
                content_type: file.type || "image/png",
                data_base64: dataUrl,
              },
            ]
      );
    };
    reader.readAsDataURL(file);
  };

  const handlePaste = (e: React.ClipboardEvent) => {
    const items = e.clipboardData?.items;
    if (!items) return;
    for (let i = 0; i < items.length; i += 1) {
      const item = items[i];
      if (item && item.type.startsWith("image/")) {
        const file = item.getAsFile();
        if (file) {
          appendImageFile(file);
        }
      }
    }
  };

  const handleCopyDiagLogs = async () => {
    try {
      await navigator.clipboard.writeText(logSnapshot?.log_text || "");
      onShowToast(t("app.fbLogsCopiedToast"));
    } catch {
      // ignore clipboard errors
    }
  };

  const handleClearDiagLogs = async () => {
    try {
      await remoteApi.clearDiagnosticLogs();
      await refreshDiagSnapshot(logWarnOnly);
      onShowToast(t("app.fbLogsClearedToast"));
    } catch {
      // ignore
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!description.trim() || submitting) return;
    setSubmitting(true);
    try {
      const latestSnap = consentLogs
        ? await remoteApi.getDiagnosticLogSnapshot(250, false).catch(() => logSnapshot)
        : null;
      const diagText = consentLogs && latestSnap?.log_text?.trim() ? latestSnap.log_text : null;

      const consented: string[] = [];
      if (consentVersion) consented.push("app_version");
      if (consentSystem) consented.push("system_info");
      if (diagText) consented.push("diagnostic_log");
      if (consentEmail && contactEmail.trim()) consented.push("contact_email");
      if (screenshots.length > 0) consented.push("screenshots");

      const res = await remoteApi.submitAppFeedback({
        product: "kuku-remote",
        category,
        title: "",
        description: description.trim(),
        // Strictly omit any field the user did not consent to share
        app_version: consentVersion ? appVersion : null,
        system_info: consentSystem ? sysPreview : null,
        contact_email: consentEmail && contactEmail.trim() ? contactEmail.trim() : null,
        screenshots,
        diagnostic_log: diagText,
        consented_fields: consented,
      });

      const updatedTickets = saveTicket({
        feedback_id: res.feedback_id,
        lookup_token: res.lookup_token,
      });
      setTickets(updatedTickets);
      setDescription("");
      setScreenshots([]);
      onShowToast(t("app.fbSubmittedToast"));
      setTab("history");
      void refreshHistory(updatedTickets);
    } catch (err) {
      onShowToast(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const statusLabel = (st: string) => {
    if (st === "replied") return t("app.fbStatusReplied");
    if (st === "resolved") return t("app.fbStatusResolved");
    if (st === "in_progress") return t("app.fbStatusInProgress");
    return t("app.fbStatusPending");
  };

  return (
    <div className="kr-modal-backdrop" onClick={onClose}>
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 560,
          maxHeight: "88vh",
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 12,
          overflow: "hidden",
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ fontSize: 15, fontWeight: 700 }}>{t("app.aboutModalTitle")}</div>
          <button
            type="button"
            className="kr-btn"
            style={{ height: 28, minHeight: 28, padding: "0 8px" }}
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr 1fr", gap: 6 }}>
          <button
            type="button"
            className={`kr-btn ${tab === "about" ? "primary" : ""}`}
            style={{ fontSize: 12 }}
            onClick={() => setTab("about")}
          >
            {t("app.aboutTabInfo")}
          </button>
          <button
            type="button"
            className={`kr-btn ${tab === "feedback" ? "primary" : ""}`}
            style={{ fontSize: 12 }}
            onClick={() => setTab("feedback")}
          >
            {t("app.aboutTabFeedback")}
          </button>
          <button
            type="button"
            className={`kr-btn ${tab === "history" ? "primary" : ""}`}
            style={{ fontSize: 12 }}
            onClick={() => setTab("history")}
          >
            {t("app.aboutTabHistory", { count: tickets.length })}
          </button>
        </div>

        <div className="kr-modal-scroll kr-scroll">
          {tab === "about" && (
            <>
              <AppUpdateCard
                currentVersion={appVersion}
                language={language}
                t={t}
                onShowToast={onShowToast}
                hasActiveRemoteSession={hasActiveRemoteSession}
              />

              <div
                style={{
                  padding: "12px 14px",
                  borderRadius: 10,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--accent-border)",
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  flexWrap: "wrap",
                  gap: 10,
                }}
              >
                <div>
                  <div style={{ fontSize: 15, fontWeight: 700 }}>{t("app.brand")}</div>
                  <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 3 }}>
                    {t("app.aboutCurrentVersion", { version: appVersion })} ·{" "}
                    {t("app.aboutPlatformBadge", { platform: flavorInfo?.os_platform ?? "native" })}
                  </div>
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap", marginTop: 8 }}>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 26, minHeight: 26, padding: "0 10px", fontSize: 11.5 }}
                      onClick={() => void remoteApi.openExternalUrl("https://github.com/kukuvm/kuku-remote")}
                    >
                      GitHub · kuku-remote (AGPL-3.0) ↗
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 26, minHeight: 26, padding: "0 10px", fontSize: 11.5 }}
                      onClick={() => void remoteApi.openExternalUrl("https://github.com/kukuvm/kuku-relay")}
                    >
                      GitHub · kuku-relay (MIT) ↗
                    </button>
                  </div>
                </div>
                <button
                  type="button"
                  className="kr-btn primary"
                  onClick={() => setTab("feedback")}
                >
                  {t("app.aboutFeedbackEntryBtn")}
                </button>
              </div>

              <div
                style={{
                  padding: "10px 12px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
                  <div style={{ fontSize: 12.5, fontWeight: 700 }}>{t("app.fbDiagCardTitle")}</div>
                  <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                    {t("app.fbConsentLogsMeta", {
                      lines: logSnapshot?.total_lines ?? 0,
                      alerts: logSnapshot?.warn_error_count ?? 0,
                    })}
                  </span>
                </div>
                {logSnapshot?.log_file_path && (
                  <code style={{ fontSize: 10.5, color: "var(--text-muted)", wordBreak: "break-all" }}>
                    {t("app.fbDiagCardPath", { path: logSnapshot.log_file_path })}
                  </code>
                )}
                {logSnapshot?.adb_pull_hint && (
                  <code style={{ fontSize: 10.5, color: "var(--text-secondary)", wordBreak: "break-all" }}>
                    {logSnapshot.adb_pull_hint}
                  </code>
                )}
                <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 9px" }}
                    onClick={() => setShowLogPreview((v) => !v)}
                  >
                    {showLogPreview ? t("app.fbHideLogsBtn") : t("app.fbPreviewLogsBtn")}
                  </button>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 9px" }}
                    disabled={!logSnapshot?.log_text}
                    onClick={() => void handleCopyDiagLogs()}
                  >
                    {t("app.fbCopyLogsBtn")}
                  </button>
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 9px" }}
                    onClick={() => void handleClearDiagLogs()}
                  >
                    {t("app.fbClearLogsBtn")}
                  </button>
                  {showLogPreview && (
                    <label style={{ display: "flex", alignItems: "center", gap: 4, fontSize: 11, color: "var(--text-secondary)", cursor: "pointer", marginLeft: "auto" }}>
                      <input
                        type="checkbox"
                        checked={logWarnOnly}
                        onChange={(e) => setLogWarnOnly(e.target.checked)}
                      />
                      <span>{t("app.fbLogsWarnOnly")}</span>
                    </label>
                  )}
                </div>
                {showLogPreview && (
                  <pre
                    style={{
                      margin: 0,
                      padding: "8px 10px",
                      maxHeight: 160,
                      overflow: "auto",
                      borderRadius: 7,
                      background: "var(--bg-surface, rgba(0,0,0,0.22))",
                      border: "1px solid var(--border-subtle)",
                      fontSize: 10.5,
                      lineHeight: 1.45,
                      whiteSpace: "pre-wrap",
                      wordBreak: "break-all",
                    }}
                  >
                    {logSnapshot?.log_text || "—"}
                  </pre>
                )}
              </div>

              <div style={{ fontSize: 13, fontWeight: 700 }}>{t("app.aboutChangelogHeading")}</div>
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                {changelogs.map((cl) => {
                  const title = isZh ? cl.title_zh : cl.title_en;
                  const items = isZh ? cl.items_zh : cl.items_en;
                  return (
                    <div
                      key={cl.version}
                      style={{
                        padding: "10px 12px",
                        borderRadius: 9,
                        background: "var(--bg-elevated)",
                        border: "1px solid var(--border-subtle)",
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                        <span style={{ fontWeight: 700, fontSize: 13 }}>
                          v{cl.version} · {title}
                        </span>
                        {cl.date && (
                          <span style={{ fontSize: 11, color: "var(--text-muted)", flexShrink: 0 }}>
                            {cl.date}
                          </span>
                        )}
                      </div>
                      <ul style={{ margin: "6px 0 0", paddingLeft: 18, fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.6 }}>
                        {items.map((line, idx) => (
                          <li key={idx}>{line}</li>
                        ))}
                      </ul>
                    </div>
                  );
                })}
              </div>
            </>
          )}

          {tab === "feedback" && (
            <form onSubmit={handleSubmit} onPaste={handlePaste} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <span style={{ fontSize: 12.5, color: "var(--text-secondary)", flexShrink: 0 }}>
                  {t("app.fbCategoryLabel")}
                </span>
                <select
                  className="kr-input"
                  style={{ flex: 1 }}
                  value={category}
                  onChange={(e) => {
                    const nextCat = e.target.value;
                    setCategory(nextCat);
                    if (nextCat === "bug" || nextCat === "connection" || nextCat === "performance") {
                      setConsentLogs(true);
                    }
                  }}
                >
                  <option value="bug">{t("app.fbCatBug")}</option>
                  <option value="connection">{t("app.fbCatConnection")}</option>
                  <option value="performance">{t("app.fbCatPerformance")}</option>
                  <option value="feature">{t("app.fbCatFeature")}</option>
                  <option value="account">{t("app.fbCatAccount")}</option>
                  <option value="other">{t("app.fbCatOther")}</option>
                </select>
              </div>

              <textarea
                className="kr-input"
                rows={4}
                required
                value={description}
                onChange={(e) => setDescription(e.target.value)}
                placeholder={t("app.fbDescPlaceholder")}
                style={{ resize: "vertical", minHeight: 92, padding: "8px 10px", lineHeight: 1.5 }}
              />

              {/* Optional Screenshots */}
              <div
                style={{
                  padding: "9px 11px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                  <span style={{ fontSize: 12, color: "var(--text-secondary)" }}>
                    {t("app.fbScreenshotsLabel")}
                  </span>
                  {screenshots.length < 3 && (
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 26, minHeight: 26, fontSize: 11.5, padding: "0 9px" }}
                      onClick={() => fileInputRef.current?.click()}
                    >
                      {t("app.fbAddScreenshotBtn")}
                    </button>
                  )}
                  <input
                    ref={fileInputRef}
                    type="file"
                    accept="image/png,image/jpeg,image/webp"
                    multiple
                    style={{ display: "none" }}
                    onChange={(e) => {
                      const files = Array.from(e.target.files ?? []);
                      files.slice(0, 3 - screenshots.length).forEach(appendImageFile);
                      e.target.value = "";
                    }}
                  />
                </div>
                {screenshots.length > 0 && (
                  <div style={{ display: "flex", gap: 8, flexWrap: "wrap" }}>
                    {screenshots.map((shot, idx) => (
                      <div
                        key={idx}
                        style={{
                          position: "relative",
                          width: 84,
                          height: 64,
                          borderRadius: 7,
                          overflow: "hidden",
                          border: "1px solid var(--border-subtle)",
                          background: "#000",
                        }}
                      >
                        <img
                          src={shot.data_base64}
                          alt={shot.file_name}
                          style={{ width: "100%", height: "100%", objectFit: "cover" }}
                        />
                        <button
                          type="button"
                          onClick={() => setScreenshots((prev) => prev.filter((_, i) => i !== idx))}
                          style={{
                            position: "absolute",
                            top: 2,
                            right: 2,
                            width: 18,
                            height: 18,
                            borderRadius: 999,
                            border: "none",
                            background: "rgba(0,0,0,0.72)",
                            color: "#fff",
                            fontSize: 11,
                            cursor: "pointer",
                          }}
                        >
                          ×
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {/* Explicit Granular User Consent Box */}
              <div
                style={{
                  padding: "10px 12px",
                  borderRadius: 9,
                  background: "var(--bg-elevated)",
                  border: "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 11.5, fontWeight: 600, color: "var(--text-secondary)" }}>
                  {t("app.fbPrivacyHeading")}
                </div>

                <label style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, fontSize: 12, cursor: "pointer" }}>
                  <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={consentVersion}
                      onChange={(e) => setConsentVersion(e.target.checked)}
                    />
                    <span>{t("app.fbConsentVersion")}</span>
                  </span>
                  <code style={{ fontSize: 11, color: "var(--text-muted)" }}>v{appVersion}</code>
                </label>

                <label style={{ display: "flex", flexDirection: "column", gap: 3, fontSize: 12, cursor: "pointer" }}>
                  <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={consentSystem}
                      onChange={(e) => setConsentSystem(e.target.checked)}
                    />
                    <span>{t("app.fbConsentSystem")}</span>
                  </span>
                  <code style={{ fontSize: 10.5, color: "var(--text-muted)", paddingLeft: 20 }}>
                    {sysPreviewText}
                  </code>
                </label>

                <div style={{ display: "flex", flexDirection: "column", gap: 5, fontSize: 12 }}>
                  <label style={{ display: "flex", alignItems: "flex-start", gap: 6, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      style={{ marginTop: 2 }}
                      checked={consentLogs}
                      onChange={(e) => setConsentLogs(e.target.checked)}
                    />
                    <span style={{ flex: 1, lineHeight: 1.45 }}>{t("app.fbConsentLogs")}</span>
                  </label>
                  <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap", paddingLeft: 20 }}>
                    <code style={{ fontSize: 10.5, color: "var(--text-muted)" }}>
                      {t("app.fbConsentLogsMeta", {
                        lines: logSnapshot?.total_lines ?? 0,
                        alerts: logSnapshot?.warn_error_count ?? 0,
                      })}
                    </code>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 22, minHeight: 22, fontSize: 10.5, padding: "0 7px" }}
                      onClick={() => setShowLogPreview((v) => !v)}
                    >
                      {showLogPreview ? t("app.fbHideLogsBtn") : t("app.fbPreviewLogsBtn")}
                    </button>
                    <button
                      type="button"
                      className="kr-btn"
                      style={{ height: 22, minHeight: 22, fontSize: 10.5, padding: "0 7px" }}
                      disabled={!logSnapshot?.log_text}
                      onClick={() => void handleCopyDiagLogs()}
                    >
                      {t("app.fbCopyLogsBtn")}
                    </button>
                    {showLogPreview && (
                      <label style={{ display: "flex", alignItems: "center", gap: 4, fontSize: 10.5, color: "var(--text-secondary)", cursor: "pointer" }}>
                        <input
                          type="checkbox"
                          checked={logWarnOnly}
                          onChange={(e) => setLogWarnOnly(e.target.checked)}
                        />
                        <span>{t("app.fbLogsWarnOnly")}</span>
                      </label>
                    )}
                  </div>
                  {showLogPreview && (
                    <pre
                      style={{
                        margin: "2px 0 0 20px",
                        padding: "7px 9px",
                        maxHeight: 150,
                        overflow: "auto",
                        borderRadius: 7,
                        background: "var(--bg-surface, rgba(0,0,0,0.22))",
                        border: "1px solid var(--border-subtle)",
                        fontSize: 10.5,
                        lineHeight: 1.45,
                        whiteSpace: "pre-wrap",
                        wordBreak: "break-all",
                      }}
                    >
                      {logSnapshot?.log_text || "—"}
                    </pre>
                  )}
                </div>

                <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, cursor: "pointer" }}>
                  <input
                    type="checkbox"
                    checked={consentEmail}
                    onChange={(e) => setConsentEmail(e.target.checked)}
                  />
                  <span>{t("app.fbConsentEmail")}</span>
                </label>

                {consentEmail && (
                  <input
                    className="kr-input"
                    type="email"
                    value={contactEmail}
                    onChange={(e) => setContactEmail(e.target.value)}
                    placeholder={t("app.fbEmailPlaceholder")}
                  />
                )}
              </div>

              <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
                <button type="button" className="kr-btn" onClick={onClose}>
                  {t("app.cancel")}
                </button>
                <button
                  type="submit"
                  className="kr-btn primary"
                  disabled={submitting || description.trim().length < 4}
                >
                  {submitting ? t("app.fbSubmittingBtn") : t("app.fbSubmitBtn")}
                </button>
              </div>
            </form>
          )}

          {tab === "history" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 28, minHeight: 28, fontSize: 11.5 }}
                  disabled={historyLoading}
                  onClick={() => void refreshHistory()}
                >
                  {t("app.fbHistoryRefreshBtn")}
                </button>
              </div>

              {tickets.length === 0 ? (
                <div style={{ padding: "24px 12px", textAlign: "center", fontSize: 12.5, color: "var(--text-muted)" }}>
                  {t("app.fbHistoryEmpty")}
                </div>
              ) : (
                historyItems.map((item) => (
                  <div
                    key={item.feedback_id}
                    style={{
                      padding: "10px 12px",
                      borderRadius: 9,
                      background: "var(--bg-elevated)",
                      border: "1px solid var(--border-subtle)",
                      display: "flex",
                      flexDirection: "column",
                      gap: 7,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                      <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                        #{item.feedback_id.slice(0, 11)} · {new Date(item.created_at_ms).toLocaleString()}
                      </span>
                      <span
                        className={`kr-status-pill ${item.replies.length > 0 ? "online" : ""}`}
                        style={{ fontSize: 11, padding: "1px 7px" }}
                      >
                        {statusLabel(item.status)}
                      </span>
                    </div>
                    <div style={{ fontSize: 12.5, lineHeight: 1.5 }}>{item.description_excerpt}</div>

                    {item.replies.length > 0 ? (
                      item.replies.map((rep) => (
                        <div
                          key={rep.reply_id}
                          style={{
                            marginTop: 4,
                            padding: "8px 10px",
                            borderRadius: 8,
                            background: "var(--accent-soft)",
                            border: "1px solid var(--accent-border)",
                            fontSize: 12,
                            lineHeight: 1.55,
                          }}
                        >
                          <div style={{ fontWeight: 700, marginBottom: 3 }}>
                            {rep.responder_name} · {new Date(rep.created_at_ms).toLocaleString()}
                          </div>
                          <div style={{ whiteSpace: "pre-wrap" }}>{rep.body_text}</div>
                        </div>
                      ))
                    ) : (
                      <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                        {t("app.fbWaitingReplyHint")}
                      </div>
                    )}
                  </div>
                ))
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
