import { useCallback, useEffect, useState } from "react";
import { listenHostEvent, remoteApi } from "../api/remote";
import type {
  AppUpdateCheckView,
  AppUpdateProgressEvent,
  ClientAnnouncementItem,
  PublicChangelogEntry,
} from "../types/remote";

const READ_IDS_STORAGE_KEY = "kuku_remote_read_announcements_v1";
const READ_SYNC_EVENT = "kuku-announcements-read-changed";

export function loadReadAnnouncementIds(): Set<string> {
  try {
    const raw = window.localStorage.getItem(READ_IDS_STORAGE_KEY);
    if (!raw) return new Set();
    const arr = JSON.parse(raw);
    if (!Array.isArray(arr)) return new Set();
    return new Set(arr.filter((v): v is string => typeof v === "string"));
  } catch {
    return new Set();
  }
}

export function markAnnouncementIdsRead(ids: string[]) {
  if (ids.length === 0) return;
  const cur = loadReadAnnouncementIds();
  for (const id of ids) {
    cur.add(id);
  }
  try {
    window.localStorage.setItem(READ_IDS_STORAGE_KEY, JSON.stringify(Array.from(cur).slice(-300)));
  } catch {
    // ignore storage errors
  }
  window.dispatchEvent(new CustomEvent(READ_SYNC_EVENT));
}

function normalizeVersionTag(v: string | undefined | null): string {
  return (v ?? "").trim().replace(/^v/i, "");
}

function formatBytesSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0.0 MB";
  if (bytes < 1024 * 1024) {
    return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatSpeedPerSec(bps: number): string {
  if (!Number.isFinite(bps) || bps <= 0) return "";
  if (bps >= 1024 * 1024) {
    return `${(bps / (1024 * 1024)).toFixed(2)} MB/s`;
  }
  return `${Math.max(1, Math.round(bps / 1024))} KB/s`;
}

export function useAppUpdateProgress(targetVersion?: string | null) {
  const [progress, setProgress] = useState<AppUpdateProgressEvent | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void listenHostEvent<AppUpdateProgressEvent>("app-update-progress", (ev) => {
      if (cancelled || !ev.payload) return;
      const targetNorm = normalizeVersionTag(targetVersion);
      const evNorm = normalizeVersionTag(ev.payload.version);
      if (targetNorm && evNorm && targetNorm !== evNorm) return;
      setProgress(ev.payload);
    }).then((fn) => {
      unlisten = fn;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [targetVersion]);

  return [progress, setProgress] as const;
}

export function useResolvedTargetChangelog(updateInfo: AppUpdateCheckView | null) {
  const [fallbackEntry, setFallbackEntry] = useState<PublicChangelogEntry | null>(null);

  useEffect(() => {
    if (!updateInfo?.has_update) {
      setFallbackEntry(null);
      return;
    }
    if (updateInfo.target_changelog) {
      setFallbackEntry(null);
      return;
    }
    let cancelled = false;
    const targetNorm = normalizeVersionTag(updateInfo.latest_version);
    void remoteApi
      .fetchAppChangelogs()
      .then((list) => {
        if (cancelled || !Array.isArray(list)) return;
        const matched =
          list.find((item) => normalizeVersionTag(item.version) === targetNorm) ?? null;
        setFallbackEntry(matched);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [updateInfo?.has_update, updateInfo?.latest_version, updateInfo?.target_changelog]);

  return updateInfo?.target_changelog ?? fallbackEntry;
}

function UpdateReleaseNotesAndProgress({
  updateInfo,
  changelog,
  progress,
  installing,
  isZh,
  t,
}: {
  updateInfo: AppUpdateCheckView;
  changelog: PublicChangelogEntry | null;
  progress: AppUpdateProgressEvent | null;
  installing: boolean;
  isZh: boolean;
  t: (key: string, params?: Record<string, string | number>) => string;
}) {
  const notesTitle = changelog
    ? (isZh ? changelog.title_zh || changelog.title_en : changelog.title_en || changelog.title_zh)
    : "";
  const notesItems = changelog
    ? isZh
      ? changelog.items_zh && changelog.items_zh.length > 0
        ? changelog.items_zh
        : changelog.items_en
      : changelog.items_en && changelog.items_en.length > 0
      ? changelog.items_en
      : changelog.items_zh
    : [];

  const showProgress =
    installing ||
    (progress != null &&
      (progress.stage === "downloading" ||
        progress.stage === "verifying" ||
        progress.stage === "applying" ||
        progress.stage === "error"));

  const pct = progress
    ? Math.min(
        100,
        Math.max(
          0,
          Math.round(
            progress.percent > 0
              ? progress.percent
              : progress.total_bytes > 0
              ? (progress.downloaded_bytes / progress.total_bytes) * 100
              : progress.stage === "verifying"
              ? 96
              : progress.stage === "applying" || progress.stage === "done"
              ? 100
              : 0
          )
        )
      )
    : 0;

  const stageLabel = !progress
    ? t("proHome.updStageDownloading")
    : progress.stage === "verifying"
    ? t("proHome.updStageVerifying")
    : progress.stage === "applying"
    ? t("proHome.updStageApplying")
    : progress.stage === "done"
    ? t("proHome.updStageDone")
    : progress.stage === "error"
    ? progress.detail || t("proHome.updStageError")
    : t("proHome.updStageDownloading");

  const totalBytes = progress?.total_bytes || updateInfo.file_size_bytes || 0;
  const dlBytes = progress?.downloaded_bytes || 0;
  const speedStr = progress ? formatSpeedPerSec(progress.speed_bps) : "";

  return (
    <>
      {changelog && (notesTitle || (notesItems && notesItems.length > 0)) && (
        <div
          style={{
            padding: "10px 12px",
            borderRadius: 9,
            background: "var(--bg-elevated)",
            border: "1px solid var(--border-subtle)",
            display: "flex",
            flexDirection: "column",
            gap: 5,
            maxHeight: 180,
            overflowY: "auto",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
            <span style={{ fontSize: 12, fontWeight: 700, color: "var(--text-strong)" }}>
              {t("proHome.updReleaseNotesHeading")}
              {notesTitle ? ` · ${notesTitle}` : ""}
            </span>
            {changelog.date && (
              <span style={{ fontSize: 11, color: "var(--text-muted)", flexShrink: 0 }}>
                {changelog.date}
              </span>
            )}
          </div>
          {notesItems && notesItems.length > 0 && (
            <ul
              style={{
                margin: 0,
                paddingLeft: 18,
                fontSize: 12,
                color: "var(--text-secondary)",
                lineHeight: 1.55,
              }}
            >
              {notesItems.map((line, idx) => (
                <li key={idx}>{line}</li>
              ))}
            </ul>
          )}
        </div>
      )}

      {showProgress && (
        <div
          style={{
            padding: "10px 12px",
            borderRadius: 9,
            background: "var(--bg-elevated)",
            border: `1px solid ${
              progress?.stage === "error" ? "var(--danger-border)" : "var(--accent-border)"
            }`,
            display: "flex",
            flexDirection: "column",
            gap: 6,
          }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              fontSize: 12,
            }}
          >
            <span
              style={{
                fontWeight: 600,
                color:
                  progress?.stage === "error" ? "var(--danger-text)" : "var(--text-strong)",
              }}
            >
              {stageLabel}
            </span>
            <span
              style={{
                fontWeight: 700,
                color: "var(--accent-text)",
                fontVariantNumeric: "tabular-nums",
                flexShrink: 0,
              }}
            >
              {pct}%
            </span>
          </div>

          <div
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={pct}
            style={{
              width: "100%",
              height: 7,
              borderRadius: 999,
              background: "rgba(148, 163, 184, 0.2)",
              overflow: "hidden",
            }}
          >
            <div
              style={{
                width: `${Math.max(progress ? pct : 8, pct)}%`,
                height: "100%",
                borderRadius: 999,
                background:
                  progress?.stage === "error"
                    ? "#ef4444"
                    : "var(--accent-btn-grad)",
                transition: "width 0.16s ease",
              }}
            />
          </div>

          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              fontSize: 11,
              color: "var(--text-muted)",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            <span>
              {totalBytes > 0
                ? `${formatBytesSize(dlBytes)} / ${formatBytesSize(totalBytes)}`
                : dlBytes > 0
                ? formatBytesSize(dlBytes)
                : ""}
            </span>
            <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
              {speedStr && <span>{speedStr}</span>}
              {updateInfo.download_url &&
                updateInfo.update_mode !== "ui_hot" &&
                updateInfo.update_mode !== "core_silent" &&
                (progress?.stage === "error" || (installing && dlBytes === 0)) && (
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 22, minHeight: 22, padding: "0 8px", fontSize: 11 }}
                    onClick={() => void remoteApi.openExternalUrl(updateInfo.download_url)}
                  >
                    {t("proHome.updBrowserDownloadBtn")}
                  </button>
                )}
            </span>
          </div>
        </div>
      )}
    </>
  );
}

let sharedAnnouncementsCache: ClientAnnouncementItem[] | null = null;
let sharedAnnouncementsFetchedAt = 0;
let sharedAnnouncementsInflight: Promise<ClientAnnouncementItem[]> | null = null;
const ANNOUNCEMENTS_SYNC_EVENT = "kuku-official-announcements-data";

async function fetchAnnouncementsShared(force = false): Promise<ClientAnnouncementItem[]> {
  const now = Date.now();
  if (!force && sharedAnnouncementsCache && now - sharedAnnouncementsFetchedAt < 30_000) {
    return sharedAnnouncementsCache;
  }
  if (!sharedAnnouncementsInflight) {
    sharedAnnouncementsInflight = remoteApi
      .fetchOfficialAnnouncements()
      .then((list) => {
        sharedAnnouncementsCache = list;
        sharedAnnouncementsFetchedAt = Date.now();
        if (typeof window !== "undefined") {
          window.dispatchEvent(new CustomEvent(ANNOUNCEMENTS_SYNC_EVENT));
        }
        return list;
      })
      .finally(() => {
        sharedAnnouncementsInflight = null;
      });
  }
  return sharedAnnouncementsInflight;
}

export function useOfficialAnnouncementsState(enabled = true) {
  const [items, setItems] = useState<ClientAnnouncementItem[]>(() => sharedAnnouncementsCache ?? []);
  const [readIds, setReadIds] = useState<Set<string>>(() => loadReadAnnouncementIds());
  const [loading, setLoading] = useState(false);

  const refresh = useCallback(async (force = true) => {
    setLoading(true);
    try {
      const list = await fetchAnnouncementsShared(force);
      setItems(list);
    } catch {
      // ignore offline
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!enabled) return;
    void refresh(false);
    const onSync = () => setReadIds(loadReadAnnouncementIds());
    const onDataSync = () => {
      if (sharedAnnouncementsCache) setItems(sharedAnnouncementsCache);
    };
    window.addEventListener(READ_SYNC_EVENT, onSync);
    window.addEventListener(ANNOUNCEMENTS_SYNC_EVENT, onDataSync);
    window.addEventListener("storage", onSync);
    return () => {
      window.removeEventListener(READ_SYNC_EVENT, onSync);
      window.removeEventListener(ANNOUNCEMENTS_SYNC_EVENT, onDataSync);
      window.removeEventListener("storage", onSync);
    };
  }, [enabled, refresh]);

  const unreadCount = items.filter((a) => !readIds.has(a.id)).length;

  return {
    items,
    readIds,
    unreadCount,
    loading,
    refresh,
    markRead: (id: string) => markAnnouncementIdsRead([id]),
    markAllRead: () => markAnnouncementIdsRead(items.map((a) => a.id)),
  };
}

async function checkSessionActiveForUiHot(hasActiveRemoteSession?: boolean): Promise<boolean> {
  if (hasActiveRemoteSession) return true;
  try {
    const hosts = await remoteApi.listConnectedHosts();
    return hosts.some((h) => h.connected);
  } catch {
    return false;
  }
}

function UiHotReadyReloadBanner({
  version,
  t,
  onLater,
  onReloadNow,
}: {
  version: string;
  t: (key: string, params?: Record<string, string | number>) => string;
  onLater: () => void;
  onReloadNow: () => void;
}) {
  return (
    <div
      style={{
        padding: "10px 12px",
        borderRadius: 9,
        background: "rgba(34, 197, 94, 0.12)",
        border: "1px solid rgba(34, 197, 94, 0.38)",
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 10,
        flexWrap: "wrap",
      }}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
        <span style={{ fontSize: 12.5, fontWeight: 700, color: "var(--online-text)" }}>
          {t("proHome.updUiHotReadyTitle", { version })}
        </span>
        <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
          {t("proHome.updUiHotReadyDesc")}
        </span>
      </div>
      <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
        <button
          type="button"
          className="kr-btn"
          style={{ height: 28, minHeight: 28, fontSize: 11.5, padding: "0 10px" }}
          onClick={onLater}
        >
          {t("proHome.updReloadLaterBtn")}
        </button>
        <button
          type="button"
          className="kr-btn primary"
          style={{ height: 28, minHeight: 28, fontSize: 11.5, padding: "0 10px" }}
          onClick={onReloadNow}
        >
          {t("proHome.updReloadNowBtn")}
        </button>
      </div>
    </div>
  );
}

export function StartupUpdateAndAnnouncementPopups({
  enabled,
  language,
  t,
  onShowToast,
  hasActiveRemoteSession = false,
}: {
  enabled: boolean;
  language: string;
  t: (key: string, params?: Record<string, string | number>) => string;
  onShowToast: (msg: string) => void;
  hasActiveRemoteSession?: boolean;
}) {
  const isZh = language.toLowerCase().startsWith("zh");
  const [updatePrompt, setUpdatePrompt] = useState<AppUpdateCheckView | null>(null);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [dismissedUpdateVer, setDismissedUpdateVer] = useState<string | null>(null);
  const [pendingUiHotVersion, setPendingUiHotVersion] = useState<string | null>(null);
  const [progress, setProgress] = useAppUpdateProgress(updatePrompt?.latest_version);
  const resolvedChangelog = useResolvedTargetChangelog(updatePrompt);

  const [popupItem, setPopupItem] = useState<ClientAnnouncementItem | null>(null);
  const [sessionDismissedIds, setSessionDismissedIds] = useState<Set<string>>(() => new Set());

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;

    void remoteApi
      .checkAppUpdate()
      .then((info) => {
        if (!cancelled && info.has_update) {
          setUpdatePrompt(info);
        }
      })
      .catch(() => {});

    void remoteApi
      .fetchOfficialAnnouncements()
      .then((list) => {
        if (cancelled) return;
        const readSet = loadReadAnnouncementIds();
        const candidate = list.find((a) => a.popup_on_launch && !readSet.has(a.id));
        if (candidate) {
          setPopupItem(candidate);
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [enabled]);

  if (!enabled && !pendingUiHotVersion) return null;

  if (pendingUiHotVersion) {
    return (
      <div
        className="kr-card"
        style={{
          position: "fixed",
          right: 16,
          bottom: 16,
          width: "min(380px, calc(100vw - 32px))",
          zIndex: 119,
          padding: 10,
          boxShadow: "0 14px 36px rgba(0, 0, 0, 0.42)",
        }}
      >
        <UiHotReadyReloadBanner
          version={pendingUiHotVersion}
          t={t}
          onLater={() => setPendingUiHotVersion(null)}
          onReloadNow={() => window.location.reload()}
        />
      </div>
    );
  }

  const showUpdateModal =
    updatePrompt && updatePrompt.has_update && dismissedUpdateVer !== updatePrompt.latest_version;
  const showAnnouncementModal =
    !showUpdateModal &&
    popupItem != null &&
    !sessionDismissedIds.has(popupItem.id) &&
    !loadReadAnnouncementIds().has(popupItem.id);

  const dismissPopupUnread = (id: string) => {
    setSessionDismissedIds((prev) => {
      const next = new Set(prev);
      next.add(id);
      return next;
    });
    setPopupItem(null);
  };

  const confirmPopupRead = (id: string) => {
    markAnnouncementIdsRead([id]);
    dismissPopupUnread(id);
  };

  if (showUpdateModal && updatePrompt) {
    return (
      <div
        className="kr-modal-backdrop"
        style={{ zIndex: 120 }}
        onClick={() => {
          if (!installingUpdate) setDismissedUpdateVer(updatePrompt.latest_version);
        }}
      >
        <div
          className="kr-card kr-modal"
          style={{ width: "min(450px, 92vw)", display: "flex", flexDirection: "column", gap: 12 }}
          onClick={(e) => e.stopPropagation()}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10 }}>
            <strong style={{ fontSize: 16, color: "var(--text-strong)" }}>
              {t("proHome.updAvailableTitle", { version: updatePrompt.latest_version })}
            </strong>
            <button
              type="button"
              className="kr-modal-close-btn"
              aria-label="Close"
              disabled={installingUpdate}
              onClick={() => setDismissedUpdateVer(updatePrompt.latest_version)}
            >
              ✕
            </button>
          </div>
          <div style={{ fontSize: 13, color: "var(--text-secondary)", lineHeight: 1.6 }}>
            {updatePrompt.update_mode === "ui_hot"
              ? t("proHome.updUiHotDesc")
              : updatePrompt.update_mode === "core_silent"
                ? t("proHome.updCoreSilentDesc")
                : t("proHome.updAvailableDesc")}
          </div>
          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
            {updatePrompt.current_version} → <strong>{updatePrompt.latest_version}</strong>
            {updatePrompt.file_size_bytes > 0
              ? updatePrompt.file_size_bytes < 1024 * 1024
                ? ` · ${Math.max(1, Math.round(updatePrompt.file_size_bytes / 1024))} KB`
                : ` · ${(updatePrompt.file_size_bytes / (1024 * 1024)).toFixed(1)} MB`
              : ""}
          </div>

          <UpdateReleaseNotesAndProgress
            updateInfo={updatePrompt}
            changelog={resolvedChangelog}
            progress={progress}
            installing={installingUpdate}
            isZh={isZh}
            t={t}
          />

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <button
              type="button"
              className="kr-btn"
              onClick={() => {
                setInstallingUpdate(false);
                setDismissedUpdateVer(updatePrompt.latest_version);
              }}
            >
              {t("proHome.updLaterBtn")}
            </button>
            <button
              type="button"
              className="kr-btn primary"
              disabled={installingUpdate}
              onClick={() => {
                setProgress(null);
                setInstallingUpdate(true);
                const stallTimer = window.setTimeout(() => {
                  setProgress((cur) => {
                    if (!cur || (cur.stage === "downloading" && cur.downloaded_bytes === 0)) {
                      setInstallingUpdate(false);
                      return {
                        stage: "error",
                        version: updatePrompt.latest_version,
                        downloaded_bytes: 0,
                        total_bytes: updatePrompt.file_size_bytes || 0,
                        percent: 0,
                        speed_bps: 0,
                        detail: t("proHome.updStageError"),
                      };
                    }
                    return cur;
                  });
                }, 20_000);
                void remoteApi
                  .downloadAndInstallAppUpdate()
                  .then((res) => {
                    if (res.startsWith("ui_hot_applied:")) {
                      const ver = res.slice("ui_hot_applied:".length);
                      setDismissedUpdateVer(updatePrompt.latest_version);
                      void checkSessionActiveForUiHot(hasActiveRemoteSession).then((sessionActive) => {
                        if (sessionActive) {
                          setPendingUiHotVersion(ver);
                          onShowToast(t("proHome.updUiHotReadyToast", { version: ver }));
                        } else {
                          onShowToast(t("proHome.updUiHotAppliedToast", { version: ver }));
                          window.setTimeout(() => window.location.reload(), 350);
                        }
                      });
                      return;
                    }
                    if (res.startsWith("core_restarting:")) {
                      const ver = res.slice("core_restarting:".length);
                      onShowToast(t("proHome.updCoreRestartToast", { version: ver }));
                      setDismissedUpdateVer(updatePrompt.latest_version);
                      return;
                    }
                    onShowToast(
                      t("proHome.updLaunchedToast", {
                        info: res.replace(/^(?:external(?:_opened)?|installer_silent):/, ""),
                      })
                    );
                    setDismissedUpdateVer(updatePrompt.latest_version);
                  })
                  .catch((e) => onShowToast(String(e)))
                  .finally(() => {
                    window.clearTimeout(stallTimer);
                    setInstallingUpdate(false);
                  });
              }}
            >
              {installingUpdate
                ? t("proHome.updInstallingBtn")
                : updatePrompt.update_mode === "ui_hot"
                  ? t("proHome.updUiHotBtn")
                  : updatePrompt.update_mode === "core_silent"
                    ? t("proHome.updCoreSilentBtn")
                    : t("proHome.updInstallNowBtn")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (showAnnouncementModal && popupItem) {
    const webUrl = (popupItem.target_url || popupItem.canonical_web_url || "").trim();
    const title = isZh ? popupItem.title_zh : popupItem.title_en || popupItem.title_zh;
    const bodyText = isZh
      ? popupItem.body_text_zh || popupItem.summary_zh
      : popupItem.body_text_en || popupItem.body_text_zh || popupItem.summary_en;

    // Image Poster Mode: solid framed card + unmistakable close button so transparent PNGs never blend into the desktop!
    if (popupItem.kind === "image_poster" && popupItem.poster_image_url) {
      return (
        <div
          className="kr-modal-backdrop"
          style={{ zIndex: 118 }}
          onClick={() => dismissPopupUnread(popupItem.id)}
        >
          <div
            className="kr-card kr-modal"
            style={{
              maxWidth: "min(460px, 90vw)",
              maxHeight: "86vh",
              padding: 14,
              display: "flex",
              flexDirection: "column",
              gap: 10,
            }}
            onClick={(e) => e.stopPropagation()}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10 }}>
              <div style={{ fontSize: 14.5, fontWeight: 700, color: "var(--text-strong)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {title}
              </div>
              <button
                type="button"
                className="kr-modal-close-btn"
                aria-label="Close"
                onClick={() => dismissPopupUnread(popupItem.id)}
              >
                ✕
              </button>
            </div>
            <img
              src={popupItem.poster_image_url}
              alt={title}
              onClick={() => {
                if (webUrl) {
                  void remoteApi.openExternalUrl(webUrl);
                }
                dismissPopupUnread(popupItem.id);
              }}
              style={{
                display: "block",
                maxWidth: "100%",
                maxHeight: "68vh",
                borderRadius: 12,
                objectFit: "contain",
                background: "var(--bg-elevated)",
                cursor: webUrl ? "pointer" : "default",
              }}
            />
            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
              <button
                type="button"
                className="kr-btn"
                onClick={() => dismissPopupUnread(popupItem.id)}
              >
                {t("proHome.annPopupCloseLater")}
              </button>
              <button
                type="button"
                className="kr-btn primary"
                onClick={() => confirmPopupRead(popupItem.id)}
              >
                {t("proHome.annPopupGotIt")}
              </button>
            </div>
          </div>
        </div>
      );
    }

    // Plain Text Popup Mode
    return (
      <div
        className="kr-modal-backdrop"
        style={{ zIndex: 118 }}
        onClick={() => dismissPopupUnread(popupItem.id)}
      >
        <div
          className="kr-card kr-modal"
          style={{ width: "min(450px, 92vw)", display: "flex", flexDirection: "column", gap: 14 }}
          onClick={(e) => e.stopPropagation()}
        >
          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", gap: 12 }}>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 16.5, fontWeight: 700, color: "var(--text-strong)", lineHeight: 1.35 }}>
                {title}
              </div>
              {popupItem.published_date && (
                <div style={{ fontSize: 11.5, color: "var(--text-muted)", marginTop: 4 }}>
                  {popupItem.published_date}
                </div>
              )}
            </div>
            <button
              type="button"
              className="kr-modal-close-btn"
              aria-label="Close"
              onClick={() => dismissPopupUnread(popupItem.id)}
            >
              ✕
            </button>
          </div>

          <div
            style={{
              fontSize: 13.5,
              color: "var(--text-primary)",
              background: "var(--bg-elevated)",
              border: "1px solid var(--border-subtle)",
              borderRadius: 11,
              padding: "12px 14px",
              lineHeight: 1.7,
              whiteSpace: "pre-wrap",
              maxHeight: "52vh",
              overflowY: "auto",
            }}
          >
            {bodyText}
          </div>

          <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            {webUrl ? (
              <button
                type="button"
                className="kr-btn"
                onClick={() => void remoteApi.openExternalUrl(webUrl)}
              >
                {t("proHome.annOpenWebBtn")}
              </button>
            ) : (
              <span />
            )}
            <div style={{ display: "flex", gap: 8 }}>
              <button
                type="button"
                className="kr-btn"
                onClick={() => dismissPopupUnread(popupItem.id)}
              >
                {t("proHome.annPopupCloseLater")}
              </button>
              <button
                type="button"
                className="kr-btn primary"
                onClick={() => confirmPopupRead(popupItem.id)}
              >
                {t("proHome.annPopupGotIt")}
              </button>
            </div>
          </div>
        </div>
      </div>
    );
  }

  return null;
}

export function AppUpdateCard({
  currentVersion,
  language = "zh-CN",
  t,
  onShowToast,
  hasActiveRemoteSession = false,
}: {
  currentVersion: string;
  language?: string;
  t: (key: string, params?: Record<string, string | number>) => string;
  onShowToast?: (msg: string) => void;
  hasActiveRemoteSession?: boolean;
}) {
  const isZh = language.toLowerCase().startsWith("zh");
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<AppUpdateCheckView | null>(null);
  const [pendingUiHotVersion, setPendingUiHotVersion] = useState<string | null>(null);
  const [progress, setProgress] = useAppUpdateProgress(updateInfo?.latest_version);
  const resolvedChangelog = useResolvedTargetChangelog(updateInfo);

  const handleCheck = async (silent = false) => {
    setChecking(true);
    try {
      const info = await remoteApi.checkAppUpdate();
      setUpdateInfo(info);
      if (!info.has_update && !silent) {
        onShowToast?.(t("proHome.updLatestToast", { version: info.current_version }));
      }
    } catch (e) {
      if (!silent) onShowToast?.(String(e));
    } finally {
      setChecking(false);
    }
  };

  useEffect(() => {
    void handleCheck(true);
  }, []);

  return (
    <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
        <div>
          <div style={{ fontSize: 14.5, fontWeight: 700 }}>{t("proHome.updCardTitle")}</div>
          <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 3 }}>
            v{currentVersion}
            {updateInfo?.has_update ? ` → v${updateInfo.latest_version}` : ""}
            {updateInfo?.has_update && updateInfo.file_size_bytes > 0
              ? ` · ${formatBytesSize(updateInfo.file_size_bytes)}`
              : ""}
          </div>
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button
            type="button"
            className="kr-btn"
            disabled={checking || installing}
            onClick={() => void handleCheck(false)}
          >
            {checking ? t("proHome.updCheckingBtn") : t("proHome.updCheckBtn")}
          </button>
          {pendingUiHotVersion && (
        <UiHotReadyReloadBanner
          version={pendingUiHotVersion}
          t={t}
          onLater={() => setPendingUiHotVersion(null)}
          onReloadNow={() => window.location.reload()}
        />
      )}
      {updateInfo?.has_update && (
            <button
              type="button"
              className="kr-btn primary"
              disabled={installing}
              onClick={() => {
                setProgress(null);
                setInstalling(true);
                const stallTimer = window.setTimeout(() => {
                  setProgress((cur) => {
                    if (!cur || (cur.stage === "downloading" && cur.downloaded_bytes === 0)) {
                      setInstalling(false);
                      return {
                        stage: "error",
                        version: updateInfo.latest_version,
                        downloaded_bytes: 0,
                        total_bytes: updateInfo.file_size_bytes || 0,
                        percent: 0,
                        speed_bps: 0,
                        detail: t("proHome.updStageError"),
                      };
                    }
                    return cur;
                  });
                }, 20_000);
                void remoteApi
                  .downloadAndInstallAppUpdate()
                  .then((res) => {
                    if (res.startsWith("ui_hot_applied:")) {
                      const ver = res.slice("ui_hot_applied:".length);
                      void checkSessionActiveForUiHot(hasActiveRemoteSession).then((sessionActive) => {
                        if (sessionActive) {
                          setPendingUiHotVersion(ver);
                          onShowToast?.(t("proHome.updUiHotReadyToast", { version: ver }));
                        } else {
                          onShowToast?.(t("proHome.updUiHotAppliedToast", { version: ver }));
                          window.setTimeout(() => window.location.reload(), 350);
                        }
                      });
                      return;
                    }
                    if (res.startsWith("core_restarting:")) {
                      const ver = res.slice("core_restarting:".length);
                      onShowToast?.(t("proHome.updCoreRestartToast", { version: ver }));
                      return;
                    }
                    onShowToast?.(
                      t("proHome.updLaunchedToast", {
                        info: res.replace(/^(?:external(?:_opened)?|installer_silent):/, ""),
                      })
                    );
                  })
                  .catch((e) => onShowToast?.(String(e)))
                  .finally(() => {
                    window.clearTimeout(stallTimer);
                    setInstalling(false);
                  });
              }}
            >
              {installing
                ? t("proHome.updInstallingBtn")
                : updateInfo.update_mode === "ui_hot"
                  ? t("proHome.updUiHotBtn")
                  : updateInfo.update_mode === "core_silent"
                    ? t("proHome.updCoreSilentBtn")
                    : t("proHome.updInstallNowBtn")}
            </button>
          )}
        </div>
      </div>
      {pendingUiHotVersion && (
        <UiHotReadyReloadBanner
          version={pendingUiHotVersion}
          t={t}
          onLater={() => setPendingUiHotVersion(null)}
          onReloadNow={() => window.location.reload()}
        />
      )}
      {updateInfo?.has_update && (
        <>
          <div style={{ fontSize: 12, color: "var(--online-text)" }}>
            {updateInfo.update_mode === "ui_hot"
              ? t("proHome.updUiHotDesc")
              : updateInfo.update_mode === "core_silent"
                ? t("proHome.updCoreSilentDesc")
                : t("proHome.updAvailableDesc")}
          </div>
          <UpdateReleaseNotesAndProgress
            updateInfo={updateInfo}
            changelog={resolvedChangelog}
            progress={progress}
            installing={installing}
            isZh={isZh}
            t={t}
          />
        </>
      )}
    </div>
  );
}

export function OfficialAnnouncementsPanel({
  language,
  t,
}: {
  language: string;
  t: (key: string, params?: Record<string, string | number>) => string;
}) {
  const isZh = language.startsWith("zh");
  const { items, readIds, unreadCount, loading, refresh, markRead, markAllRead } =
    useOfficialAnnouncementsState();

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div className="kr-card" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <span style={{ fontSize: 15, fontWeight: 700 }}>{t("proHome.annCenterTitle")}</span>
          {unreadCount > 0 && (
            <span
              style={{
                padding: "1px 8px",
                borderRadius: 999,
                background: "#ef4444",
                color: "#ffffff",
                fontSize: 11.5,
                fontWeight: 700,
              }}
            >
              {unreadCount}
            </span>
          )}
        </div>
        <div style={{ display: "flex", gap: 8 }}>
          <button type="button" className="kr-btn" disabled={loading} onClick={() => void refresh()}>
            ↻
          </button>
          {unreadCount > 0 && (
            <button type="button" className="kr-btn primary" onClick={markAllRead}>
              {t("proHome.annMarkAllRead")}
            </button>
          )}
        </div>
      </div>

      {items.length === 0 ? (
        <div className="kr-card" style={{ textAlign: "center", padding: 28, color: "var(--text-muted)", fontSize: 13 }}>
          {t("proHome.annCenterEmpty")}
        </div>
      ) : (
        items.map((item) => {
          const isRead = readIds.has(item.id);
          const title = isZh ? item.title_zh : item.title_en || item.title_zh;
          const body = isZh
            ? item.body_text_zh || item.summary_zh
            : item.body_text_en || item.body_text_zh || item.summary_en;
          const webUrl = (item.target_url || item.canonical_web_url || "").trim();

          return (
            <div
              key={item.id}
              className="kr-card"
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 10,
                borderColor: isRead ? undefined : "var(--accent-border)",
              }}
            >
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "flex-start", gap: 8 }}>
                <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                  {!isRead && (
                    <span
                      style={{
                        padding: "1px 7px",
                        borderRadius: 999,
                        background: "rgba(239, 68, 68, 0.18)",
                        color: "#fca5a5",
                        fontSize: 11,
                        fontWeight: 700,
                      }}
                    >
                      ● {t("proHome.annUnreadTag")}
                    </span>
                  )}
                  {item.pinned && (
                    <span className="kr-status-pill online">{t("proHome.annPinnedTag")}</span>
                  )}
                  <strong style={{ fontSize: 14.5 }}>{title}</strong>
                </div>
                <span style={{ fontSize: 11.5, color: "var(--text-muted)", flexShrink: 0 }}>
                  {item.published_date || new Date(item.published_at_ms).toISOString().slice(0, 10)}
                </span>
              </div>

              {item.poster_image_url && (
                <img
                  src={item.poster_image_url}
                  alt={title}
                  onClick={() => {
                    if (webUrl) void remoteApi.openExternalUrl(webUrl);
                  }}
                  style={{
                    maxWidth: "100%",
                    maxHeight: 240,
                    borderRadius: 12,
                    objectFit: "contain",
                    alignSelf: "flex-start",
                    cursor: webUrl ? "pointer" : "default",
                    border: "1px solid var(--border-subtle)",
                  }}
                />
              )}

              {body && (
                <div style={{ fontSize: 13, color: "var(--text-secondary)", lineHeight: 1.65, whiteSpace: "pre-wrap" }}>
                  {body}
                </div>
              )}

              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                {webUrl ? (
                  <button
                    type="button"
                    className="kr-btn"
                    style={{ height: 28, minHeight: 28, fontSize: 12 }}
                    onClick={() => void remoteApi.openExternalUrl(webUrl)}
                  >
                    {t("proHome.annOpenWebBtn")}
                  </button>
                ) : (
                  <span />
                )}

                <button
                  type="button"
                  className={`kr-btn ${isRead ? "" : "primary"}`}
                  style={{ height: 28, minHeight: 28, fontSize: 12 }}
                  disabled={isRead}
                  onClick={() => markRead(item.id)}
                >
                  {isRead ? `✓ ${t("proHome.annMarkedRead")}` : t("proHome.annMarkRead")}
                </button>
              </div>
            </div>
          );
        })
      )}
    </div>
  );
}
