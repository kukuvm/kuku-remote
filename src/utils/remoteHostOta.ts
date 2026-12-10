import type { RemoteHostUpdateMode, RemoteHostUpdateStatus } from "../types/remote";

export type TranslateFn = (key: string, params?: Record<string, string | number>) => string;

export function normalizeHostVersionTag(v: string | null | undefined): string {
  return (v ?? "").trim().replace(/^v/i, "");
}

export function isRemoteHostOtaActive(status: RemoteHostUpdateStatus | null | undefined): boolean {
  if (!status) return false;
  const st = status.stage.trim().toLowerCase();
  return (
    st === "checking" ||
    st === "downloading" ||
    st === "verifying" ||
    st === "staging" ||
    st === "applying" ||
    st === "handoff" ||
    st === "restarting" ||
    st === "in_progress"
  );
}

export function isRemoteHostOtaDone(status: RemoteHostUpdateStatus | null | undefined): boolean {
  if (!status) return false;
  const st = status.stage.trim().toLowerCase();
  return st === "done" || st === "applied" || st === "completed" || st === "restarted" || st === "success";
}

export function isRemoteHostOtaError(status: RemoteHostUpdateStatus | null | undefined): boolean {
  if (!status) return false;
  const st = status.stage.trim().toLowerCase();
  return st === "error" || st === "failed";
}

export function hasRemoteHostOtaUpdate(status: RemoteHostUpdateStatus | null | undefined): boolean {
  if (!status) return false;
  if (status.update_mode === "none") return false;
  if (!status.latest_version) return false;
  if (isRemoteHostOtaDone(status)) return false;
  return (
    normalizeHostVersionTag(status.latest_version) !==
    normalizeHostVersionTag(status.current_version)
  );
}

export function getRemoteHostOtaTierLabel(mode: RemoteHostUpdateMode, t: TranslateFn): string {
  switch (mode) {
    case "ui_hot":
      return t("stage.hostOtaTierUiHot");
    case "core_silent":
      return t("stage.hostOtaTierCoreSilent");
    case "full_installer":
      return t("stage.hostOtaTierFull");
    case "none":
    default:
      return t("stage.hostOtaTierNone");
  }
}

export function getRemoteHostOtaStageLabel(
  status: RemoteHostUpdateStatus,
  t: TranslateFn
): string {
  const st = status.stage.trim().toLowerCase();
  switch (st) {
    case "checking":
      return t("stage.hostOtaChecking");
    case "downloading":
      return t("proHome.updStageDownloading");
    case "verifying":
      return t("proHome.updStageVerifying");
    case "staging":
    case "applying":
    case "in_progress":
      return t("proHome.updStageApplying");
    case "handoff":
    case "restarting":
      return t("stage.hostOtaStageHandoff");
    case "done":
    case "applied":
    case "completed":
    case "restarted":
    case "success":
      return t("proHome.updStageDone");
    case "error":
    case "failed":
      return status.detail || t("proHome.updStageError");
    default:
      return status.detail || t("stage.hostOtaUpToDate");
  }
}

export function formatRemoteHostOtaBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "";
  if (bytes < 1024 * 1024) {
    return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
