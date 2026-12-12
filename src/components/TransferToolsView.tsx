import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { DragEvent as ReactDragEvent, RefObject } from "react";
import { remoteApi } from "../api/remote";
import { isPermissionDeniedError, localizeRemoteError } from "../utils/errorLocalizer";
import { resolveHostTransportSummary } from "../utils/lanTransport";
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
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatSpeed(bps?: number): string | null {
  if (!bps || !Number.isFinite(bps) || bps <= 0) return null;
  return `${formatBytes(bps)}/s`;
}

interface PathBreadcrumbItem {
  label: string;
  targetPath: string;
}

function isVirtualDrivesRoot(path: string | undefined | null): boolean {
  return path === "@drives" || path === "/@drives";
}

function buildPathBreadcrumbs(currentPath: string, drivesLabel: string): PathBreadcrumbItem[] {
  const raw = currentPath.trim();
  if (!raw) return [{ label: "/", targetPath: "/" }];

  // Remote Windows virtual drive root (`/@drives` -> `/C:` -> `/C:/Users`)
  if (raw === "/@drives" || /^\/[A-Za-z]:(?:\/|$)/.test(raw)) {
    const items: PathBreadcrumbItem[] = [{ label: drivesLabel, targetPath: "/@drives" }];
    if (raw !== "/@drives") {
      const parts = raw.slice(1).split("/").filter(Boolean);
      for (let i = 0; i < parts.length; i++) {
        items.push({
          label: parts[i],
          targetPath: `/${parts.slice(0, i + 1).join("/")}`,
        });
      }
    }
    return items;
  }

  // Local Windows drive root (`@drives` -> `C:\` -> `C:\Users`)
  if (raw === "@drives" || /^[A-Za-z]:(?:[\\/]|$)/.test(raw)) {
    const items: PathBreadcrumbItem[] = [{ label: drivesLabel, targetPath: "@drives" }];
    if (raw !== "@drives") {
      const drive = raw.slice(0, 2);
      items.push({ label: drive, targetPath: `${drive}\\` });
      const rest = raw.slice(2).split(/[\\/]+/).filter(Boolean);
      for (let i = 0; i < rest.length; i++) {
        items.push({
          label: rest[i],
          targetPath: `${drive}\\${rest.slice(0, i + 1).join("\\")}`,
        });
      }
    }
    return items;
  }

  // POSIX path (`/` -> `/sdcard` -> `/sdcard/Download`)
  const items: PathBreadcrumbItem[] = [{ label: "/", targetPath: "/" }];
  const segs = raw.split("/").filter(Boolean);
  for (let i = 0; i < segs.length; i++) {
    items.push({
      label: segs[i],
      targetPath: `/${segs.slice(0, i + 1).join("/")}`,
    });
  }
  return items;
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
  errorPermissionDenied?: boolean;
  disabled?: boolean;
  disabledHint?: string;
  canBack: boolean;
  selectedPaths: Set<string>;
  transferDisabled: boolean;
  transferLabel: string;
  quickLabel: string;
  dropDestFallback?: string;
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
  onDropUploadFiles?: (files: File[]) => void;
  onDropPeerPaths?: (paths: string[]) => void;
  nativeExternalDragOver?: boolean;
  paneDomRef?: RefObject<HTMLDivElement | null>;
}

/** Dual-pane symmetric local/remote file browser with breadcrumbs and drag-drop upload. */
function FileBrowserPane(props: FileBrowserPaneProps) {
  const {
    t,
    side,
    title,
    subtitle,
    listing,
    loading,
    error,
    errorPermissionDenied = false,
    disabled,
    disabledHint,
    canBack,
    selectedPaths,
    transferDisabled,
    transferLabel,
    quickLabel,
    dropDestFallback,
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
    onDropUploadFiles,
    onDropPeerPaths,
    nativeExternalDragOver = false,
    paneDomRef,
  } = props;

  const [pathDraft, setPathDraft] = useState("");
  const [editingPath, setEditingPath] = useState(false);
  const [filterText, setFilterText] = useState("");
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const dragDepthRef = useRef(0);

  useEffect(() => {
    setPathDraft(listing?.current_path ?? "");
    setEditingPath(false);
    setCreatingFolder(false);
    setConfirmingDelete(false);
  }, [listing?.current_path]);

  const atDrivesRoot = isVirtualDrivesRoot(listing?.current_path);
  const breadcrumbs = useMemo(
    () => buildPathBreadcrumbs(listing?.current_path ?? "", t("drawer.fmDrivesRoot")),
    [listing?.current_path, t]
  );

  const filteredEntries = useMemo(() => {
    const all = listing?.entries ?? [];
    const q = filterText.trim().toLowerCase();
    if (!q) return all;
    return all.filter((e) => e.name.toLowerCase().includes(q));
  }, [listing?.entries, filterText]);

  const selectedCount = selectedPaths.size;
  const expectedPeerSide = side === "local" ? "remote" : "local";
  const canAcceptDrop = Boolean(
    (onDropUploadFiles || onDropPeerPaths) && !disabled && !atDrivesRoot
  );

  const hasDraggedFiles = (e: ReactDragEvent<HTMLElement>): boolean =>
    Boolean(onDropUploadFiles) && Array.from(e.dataTransfer?.types ?? []).includes("Files");

  const hasPeerPaneDrag = (e: ReactDragEvent<HTMLElement>): boolean =>
    Boolean(onDropPeerPaths) &&
    Array.from(e.dataTransfer?.types ?? []).includes(`application/x-kuku-fm-${expectedPeerSide}`);

  const handleDragEnter = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop || (!hasDraggedFiles(e) && !hasPeerPaneDrag(e))) return;
    e.preventDefault();
    e.stopPropagation();
    dragDepthRef.current += 1;
    setDragOver(true);
  };

  const handleDragOver = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop || (!hasDraggedFiles(e) && !hasPeerPaneDrag(e))) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "copy";
    if (!dragOver) setDragOver(true);
  };

  const handleDragLeave = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop) return;
    e.preventDefault();
    e.stopPropagation();
    dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
    if (dragDepthRef.current === 0) {
      setDragOver(false);
    }
  };

  const handleDrop = (e: ReactDragEvent<HTMLDivElement>) => {
    if (!canAcceptDrop) return;
    e.preventDefault();
    e.stopPropagation();
    dragDepthRef.current = 0;
    setDragOver(false);
    if (onDropPeerPaths && hasPeerPaneDrag(e)) {
      const raw = e.dataTransfer?.getData(`application/x-kuku-fm-${expectedPeerSide}`);
      if (raw) {
        try {
          const parsed = JSON.parse(raw) as { paths?: string[] };
          if (Array.isArray(parsed?.paths) && parsed.paths.length > 0) {
            onDropPeerPaths(parsed.paths);
            return;
          }
        } catch {
          // ignore malformed drag payload
        }
      }
    }
    if (onDropUploadFiles) {
      const files = Array.from(e.dataTransfer?.files ?? []);
      if (files.length > 0) {
        onDropUploadFiles(files);
      }
    }
  };

  const showDropBanner = (dragOver || nativeExternalDragOver) && canAcceptDrop;

  return (
    <div
      ref={paneDomRef}
      className="kr-fm-pane"
      style={{ position: "relative" }}
      onDragEnter={handleDragEnter}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
    >
      {showDropBanner && (
        <div
          style={{
            position: "absolute",
            inset: 6,
            zIndex: 25,
            borderRadius: 10,
            border: "2px dashed var(--accent)",
            background: "rgba(15, 23, 42, 0.84)",
            backdropFilter: "blur(6px)",
            WebkitBackdropFilter: "blur(6px)",
            color: "#f8fafc",
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            gap: 6,
            padding: 16,
            textAlign: "center",
            pointerEvents: "none",
          }}
        >
          <div style={{ fontSize: 22 }}>📥</div>
          <div style={{ fontSize: 13.5, fontWeight: 700 }}>
            {side === "local" ? t("drawer.fmDropReceiveTitle") : t("drawer.fmDropOverlayTitle")}
          </div>
          <div
            style={{
              fontSize: 11.5,
              color: "rgba(226, 232, 240, 0.85)",
              maxWidth: "90%",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {t("drawer.fmDropOverlaySub", {
              dir: listing?.current_path || dropDestFallback || "/",
            })}
          </div>
        </div>
      )}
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
          {editingPath ? (
            <form
              style={{ flex: 1, minWidth: 110, display: "flex", gap: 4 }}
              onSubmit={(e) => {
                e.preventDefault();
                setEditingPath(false);
                if (!disabled && pathDraft.trim()) onNavigate(pathDraft.trim());
              }}
            >
              <input
                className="kr-input"
                style={{ height: 28, fontSize: 12, padding: "0 8px", borderRadius: 7, flex: 1 }}
                value={pathDraft}
                disabled={disabled}
                autoFocus
                onChange={(e) => setPathDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    setPathDraft(listing?.current_path ?? "");
                    setEditingPath(false);
                  }
                }}
                onBlur={() => setEditingPath(false)}
              />
            </form>
          ) : (
            <div
              style={{
                flex: 1,
                minWidth: 110,
                height: 28,
                padding: "0 6px",
                borderRadius: 7,
                border: "1px solid var(--border-subtle)",
                background: "var(--bg-subbox)",
                display: "flex",
                alignItems: "center",
                gap: 2,
                overflowX: "auto",
                scrollbarWidth: "none",
              }}
              onDoubleClick={() => {
                if (!disabled) setEditingPath(true);
              }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 2,
                  flex: 1,
                  minWidth: 0,
                  overflowX: "auto",
                  scrollbarWidth: "none",
                }}
              >
                {breadcrumbs.map((crumb, idx) => {
                  const isLast = idx === breadcrumbs.length - 1;
                  return (
                    <span
                      key={`${crumb.targetPath}-${idx}`}
                      style={{ display: "inline-flex", alignItems: "center", gap: 2, flexShrink: 0 }}
                    >
                      {idx > 0 && (
                        <span style={{ fontSize: 10.5, color: "var(--text-muted)", opacity: 0.65 }}>
                          /
                        </span>
                      )}
                      <button
                        type="button"
                        disabled={disabled}
                        onClick={() => onNavigate(crumb.targetPath)}
                        style={{
                          border: "none",
                          background: isLast ? "var(--accent-soft)" : "transparent",
                          color: isLast ? "var(--accent-text)" : "var(--text-secondary)",
                          fontWeight: isLast ? 600 : 500,
                          fontSize: 11.5,
                          padding: "2px 5px",
                          borderRadius: 5,
                          cursor: disabled ? "default" : "pointer",
                          maxWidth: 140,
                          overflow: "hidden",
                          textOverflow: "ellipsis",
                          whiteSpace: "nowrap",
                        }}
                        title={crumb.targetPath}
                      >
                        {crumb.label}
                      </button>
                    </span>
                  );
                })}
              </div>
              <button
                type="button"
                disabled={disabled}
                title={t("drawer.fmEditPathTitle")}
                aria-label={t("drawer.fmEditPathTitle")}
                onClick={() => setEditingPath(true)}
                style={{
                  border: "none",
                  background: "transparent",
                  color: "var(--text-muted)",
                  fontSize: 11,
                  padding: "2px 4px",
                  borderRadius: 4,
                  cursor: disabled ? "default" : "pointer",
                  flexShrink: 0,
                }}
              >
                ✎
              </button>
            </div>
          )}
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
            disabled={disabled || atDrivesRoot}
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
            {errorPermissionDenied && (
              <div style={{ fontSize: 12.5, fontWeight: 700, color: "var(--text-strong)" }}>
                🔒 {t("drawer.fmPermDeniedTitle")}
              </div>
            )}
            <span>{error}</span>
            <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
              {(listing?.parent_path || canBack) && (
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 28, fontSize: 12, padding: "0 12px" }}
                  onClick={() => {
                    if (listing?.parent_path) {
                      onUp();
                    } else {
                      onBack();
                    }
                  }}
                >
                  ↑ {t("drawer.fmUpBtn")}
                </button>
              )}
              <button
                type="button"
                className="kr-btn primary"
                style={{ height: 28, fontSize: 12, padding: "0 12px" }}
                onClick={onRefresh}
              >
                ↻ {t("drawer.fmRetryBtn")}
              </button>
            </div>
          </div>
        ) : filteredEntries.length === 0 ? (
          <div
            style={{
              padding: 24,
              textAlign: "center",
              fontSize: 12.5,
              color: "var(--text-muted)",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 8,
            }}
          >
            {filterText.trim() && (listing?.entries.length ?? 0) > 0 ? (
              <>
                <span>{t("drawer.fmFilterEmpty", { query: filterText.trim() })}</span>
                <button
                  type="button"
                  className="kr-btn"
                  style={{ height: 26, fontSize: 11.5, padding: "0 10px" }}
                  onClick={() => setFilterText("")}
                >
                  {t("drawer.fmClearFilterBtn")}
                </button>
              </>
            ) : (
              <>
                <span>📂 {t("drawer.fmEmptyDir")}</span>
                {canAcceptDrop && (
                  <span style={{ fontSize: 11.5, opacity: 0.8 }}>{t("drawer.fmDropHintEmpty")}</span>
                )}
              </>
            )}
          </div>
        ) : (
          filteredEntries.map((entry) => {
            const isSel = selectedPaths.has(entry.path);
            return (
              <div
                key={entry.path}
                className={`kr-fm-row ${isSel ? "selected" : ""}`}
                draggable={!disabled && !atDrivesRoot}
                onDragStart={(e) => {
                  if (disabled || atDrivesRoot) return;
                  const dragPaths = isSel
                    ? Array.from(selectedPaths)
                    : [entry.path];
                  e.dataTransfer.effectAllowed = "copy";
                  e.dataTransfer.setData(
                    `application/x-kuku-fm-${side}`,
                    JSON.stringify({ paths: dragPaths })
                  );
                  e.dataTransfer.setData("text/plain", entry.name);
                }}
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
  const [localPermDenied, setLocalPermDenied] = useState(false);
  const [localHistory, setLocalHistory] = useState<string[]>([]);
  const [localSelected, setLocalSelected] = useState<Set<string>>(new Set());

  // Remote pane state
  const [remoteListing, setRemoteListing] = useState<RemoteFilesListing | null>(null);
  const [remoteLoading, setRemoteLoading] = useState(false);
  const [remoteError, setRemoteError] = useState<string | null>(null);
  const [remotePermDenied, setRemotePermDenied] = useState(false);
  const [remoteHistory, setRemoteHistory] = useState<string[]>([]);
  const [remoteSelected, setRemoteSelected] = useState<Set<string>>(new Set());
  const [apkDragOver, setApkDragOver] = useState(false);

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
      setLocalPermDenied(false);
      try {
        const res = await remoteApi.listLocalFiles(path ?? null);
        if (pushHistory && localListing?.current_path && localListing.current_path !== res.current_path) {
          setLocalHistory((prev) => [...prev.slice(-24), localListing.current_path]);
        }
        setLocalListing(res);
        setLocalSelected(new Set());
      } catch (err) {
        setLocalPermDenied(isPermissionDeniedError(err));
        setLocalError(localizeRemoteError(err, t));
      } finally {
        setLocalLoading(false);
      }
    },
    [localListing?.current_path, t]
  );

  const loadRemoteDir = useCallback(
    async (path?: string | null, pushHistory = true) => {
      if (!activeHost || !activeTarget) return;
      setRemoteLoading(true);
      setRemoteError(null);
      setRemotePermDenied(false);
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
        setRemotePermDenied(isPermissionDeniedError(err));
        setRemoteError(localizeRemoteError(err, t));
      } finally {
        setRemoteLoading(false);
      }
    },
    [activeHost, activeTarget, onReconnectHost, remoteListing?.current_path, t]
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

  const uploadLocalPathsToRemoteCurrentDir = useCallback(
    async (rawPaths: string[]) => {
      if (!activeHost || !activeTarget || !remoteListing || rawPaths.length === 0) return;
      const baseDest = remoteListing.current_path;
      if (isVirtualDrivesRoot(baseDest)) return;
      try {
        const expanded = await remoteApi.expandLocalDropPaths(rawPaths);
        if (expanded.length === 0) return;
        for (const item of expanded) {
          const normRel = item.relativePath.replace(/\\/g, "/");
          const slashIdx = normRel.lastIndexOf("/");
          const subDir = slashIdx > 0 ? normRel.slice(0, slashIdx) : "";
          const targetDir = subDir ? joinChildPath(baseDest, subDir) : baseDest;
          if (item.isDir) {
            await remoteApi.createRemoteDir(
              activeHost.host_id,
              activeTarget.id,
              joinChildPath(baseDest, normRel)
            );
            continue;
          }
          const jobId = `up-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
          const startedAt = performance.now();
          setJobs((prev) => [
            {
              id: jobId,
              direction: "upload",
              fileName: item.fileName,
              sizeBytes: item.sizeBytes,
              fromPath: item.localPath,
              toPath: targetDir,
              status: "running",
            },
            ...prev,
          ]);
          try {
            const out = await remoteApi.pushLocalFileToRemote(
              activeHost.host_id,
              activeTarget.id,
              item.localPath,
              targetDir
            );
            const elapsedMs = Math.max(1, Math.round(performance.now() - startedAt));
            const speedBps =
              !out.instant_dedup_hit && item.sizeBytes > 0
                ? Math.round((item.sizeBytes * 1000) / elapsedMs)
                : undefined;
            setJobs((prev) =>
              prev.map((j) =>
                j.id === jobId
                  ? {
                      ...j,
                      status: "done",
                      detail: out.detail,
                      dedupHit: out.instant_dedup_hit,
                      elapsedMs,
                      speedBps,
                    }
                  : j
              )
            );
            onShowToast(t("drawer.fileSentToast", { detail: out.detail }));
          } catch (err) {
            const msg = localizeRemoteError(err, t);
            setJobs((prev) =>
              prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
            );
            onShowToast(msg);
          }
        }
        void loadRemoteDir(baseDest, false);
      } catch (err) {
        onShowToast(localizeRemoteError(err, t));
      }
    },
    [activeHost, activeTarget, loadRemoteDir, onShowToast, remoteListing, t]
  );

  const downloadRemotePathsToLocalCurrentDir = useCallback(
    async (remotePaths: string[]) => {
      if (!activeHost || !activeTarget || !localListing || remotePaths.length === 0) return;
      const localDest = localListing.current_path;
      if (isVirtualDrivesRoot(localDest)) return;
      const entryByPath = new Map((remoteListing?.entries ?? []).map((e) => [e.path, e]));

      for (const rp of remotePaths) {
        const meta = entryByPath.get(rp);
        const leafName = meta?.name ?? (rp.split(/[/\\]/).pop() || "file");
        const isDir = Boolean(meta?.is_dir);
        const sizeHint = meta?.size_bytes ?? 0;
        const jobId = `dl-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
        const startedAt = performance.now();
        setJobs((prev) => [
          {
            id: jobId,
            direction: "download",
            fileName: leafName,
            sizeBytes: sizeHint,
            fromPath: rp,
            toPath: localDest,
            status: "running",
          },
          ...prev,
        ]);
        try {
          if (isDir) {
            const res = await remoteApi.pullRemoteDragFilesToLocal(
              activeTarget.id,
              [rp],
              localDest
            );
            const elapsedMs = Math.max(1, Math.round(performance.now() - startedAt));
            const detailPath = res.stagedPaths[0] ?? localDest;
            const speedBps =
              res.totalBytes > 0 ? Math.round((res.totalBytes * 1000) / elapsedMs) : undefined;
            setJobs((prev) =>
              prev.map((j) =>
                j.id === jobId
                  ? {
                      ...j,
                      sizeBytes: res.totalBytes || sizeHint,
                      status: "done",
                      detail: detailPath,
                      elapsedMs,
                      speedBps,
                    }
                  : j
              )
            );
            onShowToast(t("drawer.filePulledToast", { detail: detailPath }));
          } else {
            const out = await remoteApi.pullRemoteFileToLocal(
              activeHost.host_id,
              activeTarget.id,
              rp,
              localDest
            );
            const elapsedMs = Math.max(1, Math.round(performance.now() - startedAt));
            const speedBps =
              !out.instant_dedup_hit && sizeHint > 0
                ? Math.round((sizeHint * 1000) / elapsedMs)
                : undefined;
            setJobs((prev) =>
              prev.map((j) =>
                j.id === jobId
                  ? { ...j, status: "done", detail: out.detail, elapsedMs, speedBps }
                  : j
              )
            );
            onShowToast(t("drawer.filePulledToast", { detail: out.detail }));
          }
        } catch (err) {
          const msg = localizeRemoteError(err, t);
          setJobs((prev) =>
            prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
          );
          onShowToast(msg);
        }
      }
      void loadLocalDir(localDest, false);
    },
    [activeHost, activeTarget, loadLocalDir, localListing, onShowToast, remoteListing?.entries, t]
  );

  const handleSendSelectedToRemote = async () => {
    if (!localListing) return;
    const selected = localListing.entries
      .filter((e) => localSelected.has(e.path))
      .map((e) => e.path);
    await uploadLocalPathsToRemoteCurrentDir(selected);
  };

  const handleReceiveSelectedFromRemote = async () => {
    if (!remoteListing) return;
    const selected = remoteListing.entries
      .filter((e) => remoteSelected.has(e.path))
      .map((e) => e.path);
    await downloadRemotePathsToLocalCurrentDir(selected);
  };

  const handleQuickUploadFile = async (file: File, refreshAfter = true) => {
    if (!activeHost || !activeTarget) return;
    const rawDest = remoteListing?.current_path ?? null;
    const destDir = rawDest && !isVirtualDrivesRoot(rawDest) ? rawDest : null;
    const jobId = `up-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    const startedAt = performance.now();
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
      const pushStartedAt = performance.now();
      const out = await remoteApi.pushLocalFileToRemote(
        activeHost.host_id,
        activeTarget.id,
        staged,
        destDir
      );
      const elapsedMs = Math.max(1, Math.round(performance.now() - Math.min(startedAt, pushStartedAt)));
      const netElapsedMs = Math.max(1, Math.round(performance.now() - pushStartedAt));
      const speedBps =
        !out.instant_dedup_hit && file.size > 0
          ? Math.round((file.size * 1000) / netElapsedMs)
          : undefined;
      setJobs((prev) =>
        prev.map((j) =>
          j.id === jobId
            ? {
                ...j,
                status: "done",
                detail: out.detail,
                dedupHit: out.instant_dedup_hit,
                elapsedMs,
                speedBps,
              }
            : j
        )
      );
      onShowToast(t("drawer.fileSentToast", { detail: out.detail }));
      if (refreshAfter && destDir) void loadRemoteDir(destDir, false);
    } catch (err) {
      const msg = localizeRemoteError(err, t);
      setJobs((prev) =>
        prev.map((j) => (j.id === jobId ? { ...j, status: "error", detail: msg } : j))
      );
      onShowToast(msg);
    }
  };

  const handleDropUploadBatch = async (files: File[]) => {
    if (!activeHost || !activeTarget || files.length === 0) return;
    for (let i = 0; i < files.length; i++) {
      await handleQuickUploadFile(files[i], i === files.length - 1);
    }
  };

  const remotePaneDomRef = useRef<HTMLDivElement | null>(null);
  const [nativeExternalDragOverRemote, setNativeExternalDragOverRemote] = useState(false);

  useEffect(() => {
    if (!isTargetLive) {
      setNativeExternalDragOverRemote(false);
      return;
    }
    const onNativeTransferDrop = (ev: Event) => {
      const detail = (
        ev as CustomEvent<{
          kind?: string;
          paths?: string[];
          clientX?: number;
          clientY?: number;
        }>
      ).detail;
      if (!detail) return;
      const paneEl = remotePaneDomRef.current;
      const rect = paneEl?.getBoundingClientRect();
      const overRemotePane =
        !rect ||
        rect.width <= 0 ||
        ((detail.clientX ?? 0) >= rect.left - 24 &&
          (detail.clientX ?? 0) <= rect.right + 24 &&
          (detail.clientY ?? 0) >= rect.top - 24 &&
          (detail.clientY ?? 0) <= rect.bottom + 24);
      if (detail.kind === "enter" || detail.kind === "over") {
        setNativeExternalDragOverRemote(overRemotePane);
      } else if (detail.kind === "leave" || detail.kind === "cancel") {
        setNativeExternalDragOverRemote(false);
      } else if (detail.kind === "drop" && Array.isArray(detail.paths) && detail.paths.length > 0) {
        setNativeExternalDragOverRemote(false);
        if (overRemotePane) {
          void uploadLocalPathsToRemoteCurrentDir(detail.paths);
        }
      }
    };
    window.addEventListener("kuku:transfer-native-drop", onNativeTransferDrop);
    return () => window.removeEventListener("kuku:transfer-native-drop", onNativeTransferDrop);
  }, [isTargetLive, uploadLocalPathsToRemoteCurrentDir]);

  const selectedLocalFileCount = useMemo(
    () =>
      localListing?.entries.filter((e) => localSelected.has(e.path)).length ?? 0,
    [localListing, localSelected]
  );

  const selectedRemoteFileCount = useMemo(
    () =>
      remoteListing?.entries.filter((e) => remoteSelected.has(e.path)).length ?? 0,
    [remoteListing, remoteSelected]
  );

  const remoteQuickPath =
    activeTarget?.capabilities.node_kind === "kuku_vm_instance"
      ? "/sdcard/Download/KukuShare"
      : "/";

  return (
    <div className="kr-transfer-scroll kr-scroll">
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
              <>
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
                  {connectedTargetEntries.map(({ host, target }) => {
                    const chip = resolveHostTransportSummary(t, host, { compact: true });
                    return (
                      <option key={`${host.host_id}::${target.id}`} value={`${host.host_id}::${target.id}`}>
                        [{chip.shortLabel}] {host.host_name} · {target.name}
                      </option>
                    );
                  })}
                </select>
                {activeHost && (() => {
                  const chip = resolveHostTransportSummary(t, activeHost, {
                    compact: false,
                    includeRtt: true,
                  });
                  return (
                    <span className={`kr-pro-transport-chip ${chip.tone}`}>
                      {chip.label}
                    </span>
                  );
                })()}
              </>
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

      {/* Dual-Pane Bidirectional File Browser + Queue */}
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
            errorPermissionDenied={localPermDenied}
            canBack={localHistory.length > 0}
            selectedPaths={localSelected}
            transferDisabled={
              !isTargetLive ||
              !remoteListing ||
              isVirtualDrivesRoot(remoteListing.current_path) ||
              selectedLocalFileCount === 0
            }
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
                onShowToast(localizeRemoteError(err, t));
              }
            }}
            onDeleteSelected={async () => {
              if (!localListing) return;
              for (const p of Array.from(localSelected)) {
                try {
                  await remoteApi.deleteLocalFile(p);
                } catch (err) {
                  onShowToast(localizeRemoteError(err, t));
                }
              }
              await loadLocalDir(localListing.current_path, false);
            }}
            onTransferSelected={() => void handleSendSelectedToRemote()}
            onQuickUploadClick={
              isTargetLive ? () => quickUploadInputRef.current?.click() : undefined
            }
            onDropPeerPaths={
              isTargetLive
                ? (remotePaths) => void downloadRemotePathsToLocalCurrentDir(remotePaths)
                : undefined
            }
          />

          <FileBrowserPane
            t={t}
            side="remote"
            paneDomRef={remotePaneDomRef}
            nativeExternalDragOver={nativeExternalDragOverRemote}
            title={
              activeTarget
                ? `${t("drawer.fmRemoteTitle")} · ${activeTarget.name}`
                : t("drawer.fmRemoteTitle")
            }
            subtitle={activeHost ? activeHost.host_name : undefined}
            listing={remoteListing}
            loading={remoteLoading}
            error={remoteError}
            errorPermissionDenied={remotePermDenied}
            disabled={!isTargetLive}
            disabledHint={t("drawer.fmSelectTargetHint")}
            canBack={remoteHistory.length > 0}
            selectedPaths={remoteSelected}
            transferDisabled={
              !isTargetLive ||
              !localListing ||
              isVirtualDrivesRoot(localListing.current_path) ||
              selectedRemoteFileCount === 0
            }
            transferLabel={t("drawer.fmReceiveFromRemoteBtn")}
            quickLabel={t("drawer.fmShareDirBtn")}
            dropDestFallback={remoteQuickPath}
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
                onShowToast(localizeRemoteError(err, t));
              }
            }}
            onDeleteSelected={async () => {
              if (!activeHost || !activeTarget || !remoteListing) return;
              for (const p of Array.from(remoteSelected)) {
                try {
                  await remoteApi.deleteRemoteFile(activeHost.host_id, activeTarget.id, p);
                } catch (err) {
                  onShowToast(localizeRemoteError(err, t));
                }
              }
              await loadRemoteDir(remoteListing.current_path, false);
            }}
            onTransferSelected={() => void handleReceiveSelectedFromRemote()}
            onDropUploadFiles={
              isTargetLive ? (files) => void handleDropUploadBatch(files) : undefined
            }
            onDropPeerPaths={
              isTargetLive
                ? (localPaths) => void uploadLocalPathsToRemoteCurrentDir(localPaths)
                : undefined
            }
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
                    <div
                      style={{
                        fontSize: 11,
                        color: "var(--text-muted)",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                        fontVariantNumeric: "tabular-nums",
                      }}
                      title={job.detail ?? job.toPath}
                    >
                      {formatBytes(job.sizeBytes)}
                      {formatSpeed(job.speedBps) ? ` · ${formatSpeed(job.speedBps)}` : ""} ·{" "}
                      {job.detail ?? job.toPath}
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
          <div
            className="kr-card"
            style={{
              display: "flex",
              flexDirection: "column",
              gap: 10,
              border: apkDragOver ? "1.5px dashed var(--accent)" : undefined,
              background: apkDragOver ? "var(--accent-soft)" : undefined,
              transition: "border-color 0.14s ease, background 0.14s ease",
            }}
            onDragOver={(e) => {
              if (Array.from(e.dataTransfer?.types ?? []).includes("Files")) {
                e.preventDefault();
                e.dataTransfer.dropEffect = "copy";
                if (!apkDragOver) setApkDragOver(true);
              }
            }}
            onDragLeave={() => setApkDragOver(false)}
            onDrop={(e) => {
              e.preventDefault();
              setApkDragOver(false);
              const f = e.dataTransfer?.files?.[0];
              if (f) onPickApkFile(f);
            }}
          >
            <div style={{ fontSize: 14, fontWeight: 700 }}>{t("drawer.tabApk")}</div>
            <div style={{ fontSize: 12, color: apkDragOver ? "var(--accent-text)" : "var(--text-secondary)", lineHeight: 1.5 }}>
              {apkDragOver ? t("drawer.apkDropActiveHint") : t("drawer.dropHint")}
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
