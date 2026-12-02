import { useCallback, useEffect, useState } from "react";
import { remoteApi } from "../api/remote";
import type { AppUpdateCheckView, ClientAnnouncementItem } from "../types/remote";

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

export function StartupUpdateAndAnnouncementPopups({
  enabled,
  language,
  t,
  onShowToast,
}: {
  enabled: boolean;
  language: string;
  t: (key: string, params?: Record<string, string | number>) => string;
  onShowToast: (msg: string) => void;
}) {
  const isZh = language.startsWith("zh");
  const [updatePrompt, setUpdatePrompt] = useState<AppUpdateCheckView | null>(null);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [dismissedUpdateVer, setDismissedUpdateVer] = useState<string | null>(null);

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

  if (!enabled) return null;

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
          style={{ width: "min(430px, 92vw)", display: "flex", flexDirection: "column", gap: 12 }}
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
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <button
              type="button"
              className="kr-btn"
              disabled={installingUpdate}
              onClick={() => setDismissedUpdateVer(updatePrompt.latest_version)}
            >
              {t("proHome.updLaterBtn")}
            </button>
            <button
              type="button"
              className="kr-btn primary"
              disabled={installingUpdate}
              onClick={() => {
                setInstallingUpdate(true);
                void remoteApi
                  .downloadAndInstallAppUpdate()
                  .then((res) => {
                    if (res.startsWith("ui_hot_applied:")) {
                      const ver = res.slice("ui_hot_applied:".length);
                      onShowToast(t("proHome.updUiHotAppliedToast", { version: ver }));
                      setDismissedUpdateVer(updatePrompt.latest_version);
                      window.setTimeout(() => window.location.reload(), 350);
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
                  .finally(() => setInstallingUpdate(false));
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
  t,
  onShowToast,
}: {
  currentVersion: string;
  t: (key: string, params?: Record<string, string | number>) => string;
  onShowToast?: (msg: string) => void;
}) {
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<AppUpdateCheckView | null>(null);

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
          {updateInfo?.has_update && (
            <button
              type="button"
              className="kr-btn primary"
              disabled={installing}
              onClick={() => {
                setInstalling(true);
                void remoteApi
                  .downloadAndInstallAppUpdate()
                  .then((res) => {
                    if (res.startsWith("ui_hot_applied:")) {
                      const ver = res.slice("ui_hot_applied:".length);
                      onShowToast?.(t("proHome.updUiHotAppliedToast", { version: ver }));
                      window.setTimeout(() => window.location.reload(), 350);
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
                  .finally(() => setInstalling(false));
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
      {updateInfo?.has_update && (
        <div style={{ fontSize: 12, color: "var(--online-text)" }}>
          {updateInfo.update_mode === "ui_hot"
            ? t("proHome.updUiHotDesc")
            : updateInfo.update_mode === "core_silent"
              ? t("proHome.updCoreSilentDesc")
              : t("proHome.updAvailableDesc")}
        </div>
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
