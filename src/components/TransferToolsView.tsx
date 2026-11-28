import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { remoteApi } from "../api/remote";
import type {
  BuiltinKeymapSummary,
  ConnectedHostView,
  FileTransferJob,
  KeymapProfile,
  LocalPackagePreview,
  MeshNodeSummary,
  RemoteAppEntry,
  RemoteFileEntry,
  RemoteFilesListing,
  RemoteTargetSummary,
} from "../types/remote";

interface TransferToolsViewProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  mode?: "all" | "files-only" | "apps-only";
  hosts: ConnectedHostView[];
  cloudNodes: MeshNodeSummary[];
  activeHost: ConnectedHostView | null;
  activeTarget: RemoteTargetSummary | null;
  onSelectTransferTarget: (hostId: string, targetId: string) => void;
  onConnectCloudHostForTransfer: (node: MeshNodeSummary, targetId?: string) => void;
  onReconnectHost?: (hostId: string) => Promise<boolean>;
  apps: RemoteAppEntry[];
  loadingApps: boolean;
  apkPathInput: string;
  setApkPathInput: (v: string) => void;
  apkPreview: LocalPackagePreview | null;
  installingApk: boolean;
  apkFileInputRef: RefObject<HTMLInputElement | null>;
  genericFileInputRef: RefObject<HTMLInputElement | null>;
  genericFilePath: string;
  setGenericFilePath: (v: string) => void;
  sendingFile: boolean;
  presets: BuiltinKeymapSummary[];
  activeKeymap: KeymapProfile | null;
  onGoDevices: () => void;
  onLoadApps: () => void;
  onLaunchApp: (app: RemoteAppEntry) => void;
  onPinShortcut: (app: RemoteAppEntry) => void;
  onDownloadWebClip: (app: RemoteAppEntry) => void;
  onPickApkFile: (file: File) => void;
  onPickGenericFile: (file: File) => void;
  onInspectApk: () => void;
  onInstallApk: () => void;
  onSendGenericFile: () => void;
  onTogglePreset: (preset: BuiltinKeymapSummary) => void;
  onDisableKeymap: () => void;
  onShowToast: (msg: string) => void;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatModifiedTime(ms: number): string {
  if (!ms) return "—";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function joinChildPath(dir: string, name: string): string {
  if (dir === "/" || dir === "") return `/${name}`;
  const sep = dir.includes("\\") && !dir.includes("/") ? "\\" : "/";
  const trimmed = dir.endsWith(sep) ? dir.slice(0, -1) : dir;
  return `${trimmed}${sep}${name}`;
}

interface FileBrowserPaneProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  side: "local" | "remote";
  title: string;
  subtitle?: string;
  listing: RemoteFilesListing | null;
  loading: boolean;
  error: string | null;
  disabled?: boolean;
  disabledHint?: string;
  canBack: boolean;
  selectedPaths: Set<string>;
  transferDisabled: boolean;
  transferLabel: string;
  quickLabel: string;
  onBack: () => void;
  onUp: () => void;
  onHome: () => void;
  onQuickDir: () => void;
  onRefresh: () => void;
  onNavigate: (path: string) => void;
  onToggleSelect: (entry: RemoteFileEntry, multi: boolean) => void;
  onCreateDir: (folderName: string) => Promise<void>;
  onDeleteSelected: () => Promise<void>;
  onTransferSelected: () => void;
  onQuickUploadClick?: () => void;
}

/** Reusable dual-pane file browser matching RustDesk's local/remote symmetric layout. */
function FileBrowserPane(props: FileBrowserPaneProps) {
  const {
    t,
    side,
    title,
    subtitle,
    listing,
    loading,
    error,
    disabled,
    disabledHint,
    canBack,
    selectedPaths,
    transferDisabled,
    transferLabel,
    quickLabel,
    onBack,
    onUp,
    onHome,
    onQuickDir,
    onRefresh,
    onNavigate,
    onToggleSelect,
    onCreateDir,
    onDeleteSelected,
    onTransferSelected,
    onQuickUploadClick,
  } = props;

  const [pathDraft, setPathDraft] = useState("");
  const [filterText, setFilterText] = useState("");
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [confirmingDelete, setConfirmingDelete] = useState(false);

  useEffect(() => {
    setPathDraft(listing?.current_path ?? "");
    setCreatingFolder(false);
    setConfirmingDelete(false);
  }, [listing?.current_path]);

  const filteredEntries = useMemo(() => {
    const all = listing?.entries ?? [];
    const q = filterText.trim().toLowerCase();
    if (!q) return all;
    return all.filter((e) => e.name.toLowerCase().includes(q));
  }, [listing?.entries, filterText]);

  const selectedCount = selectedPaths.size;

  return (
    <div className="kr-fm-pane">
      <div className="kr-fm-pane-head">
        {/* Title & Primary Transfer Action */}
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
            <span
              style={{
                width: 26,
                height: 26,
                borderRadius: 7,
                background: side === "local" ? "var(--accent-soft)" : "var(--bg-elevated)",
                color: side === "local" ? "var(--accent-text)" : "var(--text-primary)",
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                fontSize: 13,
                fontWeight: 700,
                flexShrink: 0,
              }}
            >
              {side === "local" ? "💻" : "📱"}
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 13.5, fontWeight: 700, whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>
                {title}
              </div>
              {subtitle && (
                <div style={{ fontSize: 11, color: "var(--text-muted)", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>
                  {subtitle}
                </div>
              )}
            </div>
          </div>

          <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
            {side === "local" && onQuickUploadClick && (
              <button
                type="button"
                className="kr-fm-icon-btn"
                onClick={onQuickUploadClick}
                title={t("drawer.fmUploadPickerBtn")}
              >
                {t("drawer.fmUploadPickerBtn")}
              </button>
            )}
            <button
              type="button"
              className="kr-btn primary"
              style={{ height: 28, padding: "0 11px", fontSize: 12 }}
              disabled={transferDisabled}
              onClick={onTransferSelected}
            >
              {transferLabel}
            </button>
          </div>
        </div>

        {/* Navigation & Folder Actions */}
        <div className="kr-fm-toolbar">
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled || !canBack}
            onClick={onBack}
            title={t("drawer.fmBackBtn")}
          >
            ‹
          </button>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled || !listing?.parent_path}
            onClick={onUp}
            title={t("drawer.fmUpBtn")}
          >
            ↑
          </button>
          <form
            style={{ flex: 1, minWidth: 110, display: "flex" }}
            onSubmit={(e) => {
              e.preventDefault();
              if (!disabled && pathDraft.trim()) onNavigate(pathDraft.trim());
            }}
          >
            <input
              className="kr-input"
              style={{ height: 28, fontSize: 12, padding: "0 8px", borderRadius: 7 }}
              value={pathDraft}
              disabled={disabled}
              onChange={(e) => setPathDraft(e.target.value)}
            />
          </form>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled}
            onClick={onHome}
            title={t("drawer.fmHomeBtn")}
          >
            ⌂
          </button>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled}
            onClick={onQuickDir}
          >
            {quickLabel}
          </button>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled}
            onClick={() => {
              setConfirmingDelete(false);
              setCreatingFolder((v) => !v);
            }}
            title={t("drawer.fmNewFolderBtn")}
          >
            +📁
          </button>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled || selectedCount === 0}
            onClick={() => {
              setCreatingFolder(false);
              setConfirmingDelete((v) => !v);
            }}
            title={t("drawer.fmDeleteBtn")}
          >
            🗑
          </button>
          <button
            type="button"
            className="kr-fm-icon-btn"
            disabled={disabled || loading}
            onClick={onRefresh}
            title={t("drawer.fmRefreshBtn")}
          >
            ↻
          </button>
        </div>

        {/* Filter Bar + Selected Count */}
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            className="kr-input"
            style={{ height: 26, fontSize: 11.5, padding: "0 8px", borderRadius: 7, flex: 1 }}
            value={filterText}
            disabled={disabled}
            onChange={(e) => setFilterText(e.target.value)}
            placeholder={t("drawer.fmFilterPlaceholder")}
          />
          {selectedCount > 0 && (
            <span style={{ fontSize: 11, color: "var(--accent-text)", fontWeight: 600, whiteSpace: "nowrap" }}>
              {t("drawer.fmSelectedCount", { count: selectedCount })}
            </span>
          )}
        </div>

        {/* Inline New Folder Bar (WebView-safe replacement for window.prompt) */}
        {creatingFolder && (
          <form
            style={{ display: "flex", gap: 6, alignItems: "center" }}
            onSubmit={(e) => {
              e.preventDefault();
              const clean = newFolderName.trim();
              if (!clean) return;
              void onCreateDir(clean).then(() => {
                setNewFolderName("");
                setCreatingFolder(false);
              });
            }}
          >
            <input
              className="kr-input"
              style={{ height: 28, fontSize: 12, padding: "0 8px", flex: 1 }}
              value={newFolderName}
              onChange={(e) => setNewFolderName(e.target.value)}
              placeholder={t("drawer.fmNewFolderPrompt")}
              autoFocus
            />
            <button type="submit" className="kr-btn primary" style={{ height: 28, fontSize: 12 }}>
              ✓
            </button>
            <button
              type="button"
              className="kr-btn"
              style={{ height: 28, fontSize: 12 }}
              onClick={() => setCreatingFolder(false)}
            >
              ✕
            </button>
          </form>
        )}

        {/* Inline Delete Confirmation Bar */}
        {confirmingDelete && selectedCount > 0 && (
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              padding: "6px 8px",
              borderRadius: 8,
              background: "var(--danger-soft)",
              border: "1px solid var(--danger-border)",
              fontSize: 11.5,
            }}
          >
            <span style={{ color: "var(--danger-text)" }}>
              {t("drawer.fmDeleteConfirm", { count: selectedCount })}
            </span>
            <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
              <button
                type="button"
                className="kr-btn danger"
                style={{ height: 24, fontSize: 11, padding: "0 8px" }}
                onClick={() => {
                  void onDeleteSelected().then(() => setConfirmingDelete(false));
                }}
              >
                {t("drawer.fmDeleteBtn")}
              </button>
              <button
                type="button"
                className="kr-btn"
                style={{ height: 24, fontSize: 11, padding: "0 8px" }}
                onClick={() => setConfirmingDelete(false)}
              >
                ✕
              </button>
            </div>
          </div>
        )}
      </div>

      {/* Column Headers */}
      <div className="kr-fm-table-head">
        <span>{t("drawer.fmColName")}</span>
        <span>{t("drawer.fmColModified")}</span>
        <span style={{ textAlign: "right" }}>{t("drawer.fmColSize")}</span>
      </div>

      {/* Scrollable Entries */}
      <div className="kr-fm-list">
        {disabled ? (
          <div style={{ padding: 24, textAlign: "center", fontSize: 12.5, color: "var(--text-secondary)", lineHeight: 1.6 }}>
            {disabledHint}
          </div>
        ) : loading && !listing ? (
          <div style={{ padding: 24, textAlign: "center", fontSize: 12.5, color: "var(--text-muted)" }}>
            {t("drawer.loadingApps")}
          </div>
        ) : error ? (
          <div
            style={{
              padding: 18,
              fontSize: 12,
              color: "var(--danger-text)",
              lineHeight: 1.5,
              display: "flex",
              flexDirection: "column",
              alignItems: "flex-start",
              gap: 10,
            }}
          >
            <span>{error}</span>
            <button
              type="button"
              className="kr-btn kr-btn-primary"
              style={{ height: 28, fontSize: 12, padding: "0 12px" }}
              onClick={onRefresh}
            >
              {t("stage.reconnectBtn")}
            </button>
          </div>
        ) : filteredEntries.length === 0 ? (
          <div style={{ padding: 24, textAlign: "center", fontSize: 12.5, color: "var(--text-muted)" }}>
            {t("drawer.fmEmptyDir")}
          </div>
        ) : (
          filteredEntries.map((entry) => {
            const isSel = selectedPaths.has(entry.path);
            return (
              <div
                key={entry.path}
                className={`kr-fm-row ${isSel ? "selected" : ""}`}
                onClick={(e) => onToggleSelect(entry, e.metaKey || e.ctrlKey || e.shiftKey)}
                onDoubleClick={() => {
                  if (entry.is_dir) {
                    onNavigate(entry.path);
                  }
                }}
              >
                <div className="kr-fm-name">
                  <input
                    type="checkbox"
                    checked={isSel}
                    onChange={() => {}}
                    onClick={(e) => {
                      e.stopPropagation();
                      onToggleSelect(entry, true);
                    }}
                    style={{ margin: 0, cursor: "pointer", flexShrink: 0 }}
                  />
                  <span style={{ flexShrink: 0 }}>{entry.is_dir ? "📁" : "📄"}</span>
                  <span style={{ overflow: "hidden", textOverflow: "ellipsis" }} title={entry.name}>
                    {entry.name}
                  </span>
                </div>
                <span className="kr-fm-meta">{formatModifiedTime(entry.modified_ms)}</span>
                <span className="kr-fm-meta" style={{ textAlign: "right" }}>
                  {entry.is_dir ? "—" : formatBytes(entry.size_bytes)}
                </span>
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}

export function TransferToolsView(props: TransferToolsViewProps) {
  const {
    t,
    mode = "all",
    hosts,
    cloudNodes,
    activeHost,
    activeTarget,
    onSelectTransferTarget,
    onConnectCloudHostForTransfer,
    onReconnectHost,
    apps,
    loadingApps,
    apkPathInput,
    setApkPathInput,
    apkPreview,
    installingApk,
    apkFileInputRef,
    genericFileInputRef,
    presets,
    activeKeymap,
    onGoDevices,
    onLoadApps,
    onLaunchApp,
    onPinShortcut,
    onDownloadWebClip,
    onPickApkFile,
    onInspectApk,
    onInstallApk,
    onTogglePreset,
    onDisableKeymap,
    onShowToast,
  } = props;

  const [subTab, setSubTab] = useState<"files" | "tools">(
    mode === "apps-only" ? "tools" : "files"
  );
  const effectiveSubTab: "files" | "tools" =
    mode === "apps-only" ? "tools" : mode === "files-only" ? "files" : subTab;

  // Local pane state
  const [localListing, setLocalListing] = useState<RemoteFilesListing | null>(null);
  const [localLoading, setLocalLoading] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [localHistory, setLocalHistory] = useState<string[]>([]);
  const [localSelected, setLocalSelected] = useState<Set<string>>(new Set());

  // Remote pane state
  const [remoteListing, setRemoteListing] = useState<RemoteFilesListing | null>(null);
  const [remoteLoading, setRemoteLoading] = useState(false);
  const [remoteError, setRemoteError] = useState<string | null>(null);
  const [remoteHistory, setRemoteHistory] = useState<string[]>([]);
  const [remoteSelected, setRemoteSelected] = useState<Set<string>>(new Set());

  // Transfer queue
  const [jobs, setJobs] = useState<FileTransferJob[]>([]);
  const quickUploadInputRef = useRef<HTMLInputElement | null>(null);

  const connectedTargetEntries = hosts.flatMap((h) =>
    h.targets.map((tg) => ({ host: h, target: tg }))
  );
  const connectedIds = new Set(hosts.map((h) => h.host_id));
  const unconnectedOnlineNodes = cloudNodes.filter(
    (n) => n.online && !connectedIds.has(n.device_id) && n.targets.length > 0
  );
  const selectedPairValue =
    activeHost && activeTarget ? `${activeHost.host_id}::${activeTarget.id}` : "";

  const isTargetLive =
    !!activeHost &&
    !!activeTarget &&
    (activeTarget.status === "running" || activeTarget.status === "online");

  const loadLocalDir = useCallback(
    async (path?: string | null, pushHistory = true) => {
      setLocalLoading(true);
      setLocalError(null);
      try {
        const res = await remoteApi.listLocalFiles(path ?? null);
        if (pushHistory && localListing?.current_path && localListing.current_path !== res.current_path) {
          setLocalHistory((prev) => [...prev.slice(-24), localListing.current_path]);
        }
        setLocalListing(res);
        setLocalSelected(new Set());
      } catch (err) {
        setLocalError(String(err));
      } finally {
        setLocalLoading(false);
      }
    },
    [localListing?.current_path]
  );

  const loadRemoteDir = useCallback(
    async (path?: string | null, pushHistory = true) => {
      if (!activeHost || !activeTarget) return;
      setRemoteLoading(true);
      setRemoteError(null);
      try {
        if (!activeHost.connected && onReconnectHost) {
          await onReconnectHost(activeHost.host_id);
        }
        let res: RemoteFilesListing;
        try {
          res = await remoteApi.listRemoteFiles(activeHost.host_id, activeTarget.id, path ?? null);
        } catch (firstErr) {
          const msg = String(firstErr).toLowerCase();
          const shouldReconnect =
            Boolean(onReconnectHost) &&
            (msg.includes("closed") ||
              msg.includes("disconnected") ||
              msg.includes("not connected") ||
              msg.includes("timed out"));
          if (shouldReconnect && onReconnectHost && (await onReconnectHost(activeHost.host_id))) {
            res = await remoteApi.listRemoteFiles(activeHost.host_id, activeTarget.id, path ?? null);
          } else {
            throw firstErr;
          }
        }
        if (pushHistory && remoteListing?.current_path && remoteListing.current_path !== res.current_path) {
          setRemoteHistory((prev) => [...prev.slice(-24), remoteListing.current_path]);
        }
        setRemoteListing(res);
        setRemoteSelected(new Set());
      } catch (err) {
        setRemoteError(String(err));
      } finally {
        setRemoteLoading(false);
      }
    },
    [activeHost, activeTarget, onReconnectHost, remoteListing?.current_path]
  );

  useEffect(() => {
    if (mode !== "apps-only") {
      void loadLocalDir(null, false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [mode]);

  useEffect(() => {
    if (
      effectiveSubTab === "tools" &&
      isTargetLive &&
      activeTarget &&
      !activeTarget.capabilities.desktop &&
      apps.length === 0 &&
      !loadingApps
    ) {
      onLoadApps();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [effectiveSubTab, isTargetLive, activeTarget?.id]);

  useEffect(() => {
    setRemoteListing(null);
    setRemoteHistory([]);
    setRemoteSelected(new Set());
    setRemoteError(null);
    if (isTargetLive && activeHost && activeTarget) {
      void loadRemoteDir(null, false);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeHost?.host_id, activeHost?.connected, activeTarget?.id, isTargetLive]);

  const toggleSelection = (
    setter: React.Dispatch<React.SetStateAction<Set<string>>>,
    entry: RemoteFileEntry,
    multi: boolean
  ) => {
    setter((prev) => {
      const next = new Set(multi ? prev : []);
      if (prev.has(entry.path) && multi) {
        next.delete(entry.path);
      } else {
        next.add(entry.path);
      }
      return next;
    });
  };

  const handleSendSelectedToRemote = async () => {
    if (!activeHost || !activeTarget || !localListing || !remoteListing) return;
    const files = localListing.entries.filter((e) => !e.is_dir && localSelected.has(e.path));
    if (files.length === 0) return;

    for (const f of files) {
      const jobId = `up-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setJobs((prev) => [
        {
          id: jobId,
          direction: "upload",
          fileName: f.name,
          sizeBytes: f.size_bytes,
          fromPath: f.path,
          toPath: remoteListing.current_path,
          status: "running",
        },
        ...prev,
      ]);
      try {
        const out = await remoteApi.pushLocalFileToRemote(
          activeHost.host_id,
          activeTarget.id,
          f.path,
          remoteListing.current_path
        );
        setJobs((prev) =>
          prev.map((j) =>
            j.id === jobId
              ? { ...j, status: "done", detail: out.detail, dedupHit: out.instant_dedup_hit }
              : j
          )
        );
        onShowToast(t("drawer.fileSentToast", { detail: out.detail }));
      } catch (err) {
        const msg = String(err);
        setJobs((prev) =>
          prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
        );
        onShowToast(msg);
      }
    }
    void loadRemoteDir(remoteListing.current_path, false);
  };

  const handleReceiveSelectedFromRemote = async () => {
    if (!activeHost || !activeTarget || !localListing || !remoteListing) return;
    const files = remoteListing.entries.filter((e) => !e.is_dir && remoteSelected.has(e.path));
    if (files.length === 0) return;

    for (const f of files) {
      const jobId = `dl-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setJobs((prev) => [
        {
          id: jobId,
          direction: "download",
          fileName: f.name,
          sizeBytes: f.size_bytes,
          fromPath: f.path,
          toPath: localListing.current_path,
          status: "running",
        },
        ...prev,
      ]);
      try {
        const out = await remoteApi.pullRemoteFileToLocal(
          activeHost.host_id,
          activeTarget.id,
          f.path,
          localListing.current_path
        );
        setJobs((prev) =>
          prev.map((j) => (j.id === jobId ? { ...j, status: "done", detail: out.detail } : j))
        );
        onShowToast(t("drawer.filePulledToast", { detail: out.detail }));
      } catch (err) {
        const msg = String(err);
        setJobs((prev) =>
          prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
        );
        onShowToast(msg);
      }
    }
    void loadLocalDir(localListing.current_path, false);
  };

  const handleQuickUploadFile = async (file: File) => {
    if (!activeHost || !activeTarget) return;
    const destDir = remoteListing?.current_path ?? null;
    const jobId = `up-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setJobs((prev) => [
      {
        id: jobId,
        direction: "upload",
        fileName: file.name,
        sizeBytes: file.size,
        fromPath: file.name,
        toPath: destDir ?? "/sdcard/Download/KukuShare",
        status: "running",
      },
      ...prev,
    ]);
    try {
      const staged = await remoteApi.stageLocalPackageFile(file);
      const out = await remoteApi.pushLocalFileToRemote(
        activeHost.host_id,
        activeTarget.id,
        staged,
        destDir
      );
      setJobs((prev) =>
        prev.map((j) =>
          j.id === jobId
            ? { ...j, status: "done", detail: out.detail, dedupHit: out.instant_dedup_hit }
            : j
        )
      );
      onShowToast(t("drawer.fileSentToast", { detail: out.detail }));
      if (destDir) void loadRemoteDir(destDir, false);
    } catch (err) {
      const msg = String(err);
      setJobs((prev) =>
        prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
      );
      onShowToast(msg);
    }
  };

  const selectedLocalFileCount = useMemo(
    () =>
      localListing?.entries.filter((e) => !e.is_dir && localSelected.has(e.path)).length ?? 0,
    [localListing, localSelected]
  );

  const selectedRemoteFileCount = useMemo(
    () =>
      remoteListing?.entries.filter((e) => !e.is_dir && remoteSelected.has(e.path)).length ?? 0,
    [remoteListing, remoteSelected]
  );

  const remoteQuickPath =
    activeTarget?.capabilities.node_kind === "kuku_vm_instance"
      ? "/sdcard/Download/KukuShare"
      : "/";

  return (
    <div
      className="kr-scroll"
      style={{
        flex: 1,
        padding: "14px 18px",
        display: "flex",
        flexDirection: "column",
        gap: 12,
      }}
    >
      {/* Hidden pickers */}
      <input
        ref={quickUploadInputRef}
        type="file"
        style={{ display: "none" }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (f) void handleQuickUploadFile(f);
        }}
      />
      <input
        ref={genericFileInputRef}
        type="file"
        style={{ display: "none" }}
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (f) void handleQuickUploadFile(f);
        }}
      />

      {/* Connected Device / VM Picker + Sub-Tab Switch */}
      <div
        className="kr-card"
        style={{ display: "flex", flexDirection: "column", gap: 10, padding: "10px 13px" }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 10, flex: 1, minWidth: 240 }}>
            <span style={{ fontSize: 13.5, fontWeight: 700, whiteSpace: "nowrap" }}>
              {t("drawer.targetDeviceLabel")}
            </span>
            {connectedTargetEntries.length > 0 ? (
              <select
                className="kr-input"
                style={{ height: 32, flex: 1, maxWidth: 380 }}
                value={selectedPairValue}
                onChange={(e) => {
                  const v = e.target.value;
                  const idx = v.indexOf("::");
                  if (idx > 0) {
                    onSelectTransferTarget(v.slice(0, idx), v.slice(idx + 2));
                  }
                }}
              >
                {connectedTargetEntries.map(({ host, target }) => (
                  <option key={`${host.host_id}::${target.id}`} value={`${host.host_id}::${target.id}`}>
                    {host.host_name} · {target.name}
                  </option>
                ))}
              </select>
            ) : (
              <button className="kr-btn" style={{ height: 30 }} onClick={onGoDevices}>
                {t("mobile.toolsGoDevicesBtn")}
              </button>
            )}
          </div>

          {mode === "all" && (
            <div style={{ display: "flex", gap: 6 }}>
              <button
                type="button"
                className={`kr-btn ${effectiveSubTab === "files" ? "primary" : ""}`}
                style={{ height: 30 }}
                onClick={() => setSubTab("files")}
              >
                {t("drawer.fmTabFiles")}
              </button>
              <button
                type="button"
                className={`kr-btn ${effectiveSubTab === "tools" ? "primary" : ""}`}
                style={{ height: 30 }}
                onClick={() => setSubTab("tools")}
              >
                {t("drawer.fmTabTools")}
              </button>
            </div>
          )}
        </div>

        {connectedTargetEntries.length === 0 && (
          <div style={{ fontSize: 12, color: "var(--text-secondary)" }}>
            {t("mobile.toolsNeedHostBanner")}
          </div>
        )}

        {unconnectedOnlineNodes.length > 0 && (
          <div style={{ display: "flex", flexWrap: "wrap", gap: 8, alignItems: "center" }}>
            <span style={{ fontSize: 12, color: "var(--text-muted)" }}>{t("drawer.connectOnlineHint")}</span>
            {unconnectedOnlineNodes.flatMap((n) =>
              n.targets.map((tg) => (
                <button
                  key={`${n.device_id}:${tg.id}`}
                  type="button"
                  className="kr-btn"
                  style={{ height: 26, minHeight: 26, fontSize: 11.5 }}
                  onClick={() => onConnectCloudHostForTransfer(n, tg.id)}
                >
                  {n.display_name} · {tg.name}
                </button>
              ))
            )}
          </div>
        )}
      </div>

      {/* RustDesk-Style Dual-Pane Bidirectional File Browser + Queue */}
      {effectiveSubTab === "files" && (
        <div className="kr-fm-shell">
          <FileBrowserPane
            t={t}
            side="local"
            title={t("drawer.fmLocalTitle")}
            subtitle={localListing?.current_path}
            listing={localListing}
            loading={localLoading}
            error={localError}
            canBack={localHistory.length > 0}
            selectedPaths={localSelected}
            transferDisabled={!isTargetLive || !remoteListing || selectedLocalFileCount === 0}
            transferLabel={t("drawer.fmSendToRemoteBtn")}
            quickLabel={t("drawer.fmDownloadsBtn")}
            onBack={() => {
              const prev = localHistory[localHistory.length - 1];
              if (!prev) return;
              setLocalHistory((h) => h.slice(0, -1));
              void loadLocalDir(prev, false);
            }}
            onUp={() => {
              if (localListing?.parent_path) void loadLocalDir(localListing.parent_path, true);
            }}
            onHome={() => void loadLocalDir("@home", true)}
            onQuickDir={() => void loadLocalDir("@downloads", true)}
            onRefresh={() => void loadLocalDir(localListing?.current_path ?? null, false)}
            onNavigate={(p) => void loadLocalDir(p, true)}
            onToggleSelect={(entry, multi) => toggleSelection(setLocalSelected, entry, multi)}
            onCreateDir={async (name) => {
              if (!localListing) return;
              try {
                await remoteApi.createLocalDir(joinChildPath(localListing.current_path, name));
                await loadLocalDir(localListing.current_path, false);
              } catch (err) {
                onShowToast(String(err));
              }
            }}
            onDeleteSelected={async () => {
              if (!localListing) return;
              for (const p of Array.from(localSelected)) {
                try {
                  await remoteApi.deleteLocalFile(p);
                } catch (err) {
                  onShowToast(String(err));
                }
              }
              await loadLocalDir(localListing.current_path, false);
            }}
            onTransferSelected={() => void handleSendSelectedToRemote()}
            onQuickUploadClick={
              isTargetLive ? () => quickUploadInputRef.current?.click() : undefined
            }
          />

          <FileBrowserPane
            t={t}
            side="remote"
            title={
              activeTarget
                ? `${t("drawer.fmRemoteTitle")} · ${activeTarget.name}`
                : t("drawer.fmRemoteTitle")
            }
            subtitle={activeHost ? activeHost.host_name : undefined}
            listing={remoteListing}
            loading={remoteLoading}
            error={remoteError}
            disabled={!isTargetLive}
            disabledHint={t("drawer.fmSelectTargetHint")}
            canBack={remoteHistory.length > 0}
            selectedPaths={remoteSelected}
            transferDisabled={!isTargetLive || !localListing || selectedRemoteFileCount === 0}
            transferLabel={t("drawer.fmReceiveFromRemoteBtn")}
            quickLabel={t("drawer.fmShareDirBtn")}
            onBack={() => {
              const prev = remoteHistory[remoteHistory.length - 1];
              if (!prev) return;
              setRemoteHistory((h) => h.slice(0, -1));
              void loadRemoteDir(prev, false);
            }}
            onUp={() => {
              if (remoteListing?.parent_path) void loadRemoteDir(remoteListing.parent_path, true);
            }}
            onHome={() => void loadRemoteDir(null, true)}
            onQuickDir={() => void loadRemoteDir(remoteQuickPath, true)}
            onRefresh={() => void loadRemoteDir(remoteListing?.current_path ?? null, false)}
            onNavigate={(p) => void loadRemoteDir(p, true)}
            onToggleSelect={(entry, multi) => toggleSelection(setRemoteSelected, entry, multi)}
            onCreateDir={async (name) => {
              if (!activeHost || !activeTarget || !remoteListing) return;
              try {
                await remoteApi.createRemoteDir(
                  activeHost.host_id,
                  activeTarget.id,
                  joinChildPath(remoteListing.current_path, name)
                );
                await loadRemoteDir(remoteListing.current_path, false);
              } catch (err) {
                onShowToast(String(err));
              }
            }}
            onDeleteSelected={async () => {
              if (!activeHost || !activeTarget || !remoteListing) return;
              for (const p of Array.from(remoteSelected)) {
                try {
                  await remoteApi.deleteRemoteFile(activeHost.host_id, activeTarget.id, p);
                } catch (err) {
                  onShowToast(String(err));
                }
              }
              await loadRemoteDir(remoteListing.current_path, false);
            }}
            onTransferSelected={() => void handleReceiveSelectedFromRemote()}
          />

          {/* Right Transfer Queue Column */}
          <div className="kr-fm-pane kr-fm-queue-pane">
            <div className="kr-fm-pane-head" style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ fontSize: 13, fontWeight: 700 }}>{t("drawer.fmQueueTitle")}</span>
              {jobs.length > 0 && (
                <button
                  type="button"
                  className="kr-fm-icon-btn"
                  style={{ height: 24, fontSize: 11 }}
                  onClick={() => setJobs((prev) => prev.filter((j) => j.status === "running"))}
                >
                  {t("drawer.fmQueueClearBtn")}
                </button>
              )}
            </div>
            <div className="kr-fm-list" style={{ padding: 10, display: "flex", flexDirection: "column", gap: 8 }}>
              {jobs.length === 0 ? (
                <div style={{ margin: "auto", textAlign: "center", fontSize: 12, color: "var(--text-muted)", lineHeight: 1.5 }}>
                  ⇄<br />{t("drawer.fmQueueEmpty")}
                </div>
              ) : (
                jobs.map((job) => (
                  <div
                    key={job.id}
                    style={{
                      padding: 9,
                      borderRadius: 9,
                      border: "1px solid var(--border-subtle)",
                      background: "var(--bg-subbox)",
                      display: "flex",
                      flexDirection: "column",
                      gap: 4,
                      fontSize: 12,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                      <span style={{ fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                        {job.direction === "upload" ? "→" : "←"} {job.fileName}
                      </span>
                      <span
                        style={{
                          fontSize: 10.5,
                          fontWeight: 600,
                          color:
                            job.status === "done"
                              ? "var(--online-text)"
                              : job.status === "error"
                              ? "var(--danger-text)"
                              : "var(--accent-text)",
                          flexShrink: 0,
                        }}
                      >
                        {job.status === "done"
                          ? job.dedupHit
                            ? `${t("drawer.fmStatusDone")} · ${t("drawer.fmDedupBadge")}`
                            : t("drawer.fmStatusDone")
                          : job.status === "error"
                          ? t("drawer.fmStatusError")
                          : t("drawer.fmStatusRunning")}
                      </span>
                    </div>
                    <div style={{ fontSize: 11, color: "var(--text-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {formatBytes(job.sizeBytes)} · {job.detail ?? job.toPath}
                    </div>
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      )}

      {/* Secondary Tools Tab: Remote Apps first (for instant mobile Apps tab), APK Installer, Keymap Presets */}
      {effectiveSubTab === "tools" && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(290px, 1fr))",
            gap: 14,
            alignItems: "start",
          }}
        >
          {/* Remote Applications & Shortcuts (Primary card in mobile 应用 tab) */}
          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontSize: 14, fontWeight: 700 }}>{t("drawer.tabApps")}</span>
              <button
                className="kr-btn primary"
                disabled={!activeHost || !activeTarget || loadingApps}
                onClick={onLoadApps}
              >
                {loadingApps ? t("drawer.loadingApps") : t("drawer.loadAppsBtn")}
              </button>
            </div>
            {apps.length === 0 && !loadingApps && (
              <div style={{ fontSize: 12, color: "var(--text-muted)", lineHeight: 1.55 }}>
                {activeTarget?.capabilities.desktop
                  ? t("mobile.appsDesktopTargetHint")
                  : t("mobile.appsEmptyHint")}
              </div>
            )}
            {apps.length > 0 && (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                {apps.map((app) => (
                  <div
                    key={app.package_name}
                    style={{
                      padding: 10,
                      borderRadius: 10,
                      border: "1px solid var(--border-subtle)",
                      background: "var(--bg-subbox)",
                      display: "flex",
                      flexDirection: "column",
                      gap: 8,
                    }}
                  >
                    <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                      {app.icon_data_url ? (
                        <img src={app.icon_data_url} alt={app.label} style={{ width: 32, height: 32, borderRadius: 8 }} />
                      ) : (
                        <div style={{ width: 32, height: 32, borderRadius: 8, background: "var(--bg-elevated)" }} />
                      )}
                      <div style={{ minWidth: 0, flex: 1 }}>
                        <div style={{ fontSize: 13, fontWeight: 600 }}>{app.label}</div>
                      </div>
                    </div>
                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                      <button className="kr-btn primary" onClick={() => onLaunchApp(app)}>
                        {t("drawer.launchAppBtn")}
                      </button>
                      <button className="kr-btn kr-hide-mobile" onClick={() => onPinShortcut(app)}>
                        {t("drawer.pinDesktopBtn")}
                      </button>
                      <button className="kr-btn" onClick={() => onDownloadWebClip(app)}>
                        {t("drawer.downloadWebClip")}
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* APK / APKS Installer */}
          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <div style={{ fontSize: 14, fontWeight: 700 }}>{t("drawer.tabApk")}</div>
            <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
              {t("drawer.dropHint")}
            </div>
            <input
              ref={apkFileInputRef}
              type="file"
              accept=".apk,.apks"
              style={{ display: "none" }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                e.target.value = "";
                if (f) onPickApkFile(f);
              }}
            />
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="kr-input"
                style={{ flex: 1, minWidth: 0 }}
                value={apkPathInput}
                onChange={(e) => setApkPathInput(e.target.value)}
                placeholder={t("drawer.apkPathPlaceholder")}
              />
              <button type="button" className="kr-btn" onClick={() => apkFileInputRef.current?.click()}>
                {t("drawer.chooseApkBtn")}
              </button>
            </div>
            <div style={{ display: "flex", gap: 8 }}>
              <button className="kr-btn" style={{ flex: 1 }} onClick={onInspectApk}>
                {t("drawer.inspectApkBtn")}
              </button>
              <button
                className="kr-btn primary"
                style={{ flex: 1 }}
                disabled={!activeHost || !activeTarget || !apkPathInput.trim() || installingApk}
                onClick={onInstallApk}
              >
                {installingApk ? t("drawer.installingApk") : t("drawer.installApkBtn")}
              </button>
            </div>
            {apkPreview && (
              <div
                style={{
                  padding: 10,
                  borderRadius: 9,
                  background: "var(--bg-subbox)",
                  border: "1px solid var(--border-subtle)",
                  fontSize: 12,
                  display: "flex",
                  flexDirection: "column",
                  gap: 4,
                }}
              >
                <div style={{ fontWeight: 600 }}>
                  {t("drawer.pkgSummary", {
                    label: apkPreview.app_label,
                    pkg: apkPreview.package_name,
                    ver: apkPreview.version_name,
                    sizeMb: (apkPreview.size_bytes / (1024 * 1024)).toFixed(1),
                    splits: apkPreview.split_count,
                  })}
                </div>
                <div style={{ color: apkPreview.arm64_compatible ? "var(--online-text)" : "var(--danger-text)" }}>
                  {apkPreview.arm64_compatible
                    ? t("drawer.abiCompatible")
                    : t("drawer.abiIncompatible", { abis: apkPreview.native_abis.join(", ") })}
                </div>
              </div>
            )}
          </div>

          {/* Keymap Presets */}
          <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
              <span style={{ fontSize: 14, fontWeight: 700 }}>{t("drawer.presetsTitle")}</span>
              {activeKeymap && (
                <button className="kr-btn" onClick={onDisableKeymap}>
                  {t("drawer.disableKeymapBtn")}
                </button>
              )}
            </div>
            {presets.map((p) => {
              const isOn = activeKeymap?.package_name === `com.kukuvm.preset.${p.id}`;
              return (
                <div
                  key={p.id}
                  style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}
                >
                  <span style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
                    {t("drawer.presetRow", { name: p.name, count: p.binding_count })}
                  </span>
                  <button className={`kr-btn ${isOn ? "active" : ""}`} onClick={() => onTogglePreset(p)}>
                    {isOn ? t("drawer.activeKeymapBtn") : t("drawer.activateKeymapBtn")}
                  </button>
                </div>
              );
            })}
          </div>
        </div>
      )}
    </div>
  );
}
