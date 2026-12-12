import { useEffect, useMemo, useState } from "react";
import type { ConnectedHostView, MeshNodeSummary, RemoteTargetSummary } from "../types/remote";
import type { DesktopTouchMode } from "../utils/kukuDesktopInput";
import { WirelessSecondDisplayIcon } from "./Icons";

export interface WirelessDesktopHostOption {
  id: string;
  name: string;
  osPlatform: string;
  online: boolean;
  connectedHost?: ConnectedHostView;
  cloudNode?: MeshNodeSummary;
  virtualDisplayReady: boolean | null;
  supportsHideHostCursor: boolean;
}

const DESKTOP_NODE_KINDS = new Set([
  "windows_desktop",
  "mac_os_desktop",
  "linux_desktop",
]);

function isExcludedNonDesktopKind(kind?: string | null): boolean {
  return (
    kind === "android_device" ||
    kind === "kuku_vm_instance" ||
    kind === "linux_server" ||
    kind === "harmony_os_mobile" ||
    kind === "harmony_os_desktop"
  );
}

function isDesktopOsName(osPlatform: string): boolean {
  const p = osPlatform.toLowerCase();
  if (p.includes("android") || p.includes("ios") || p.includes("iphone") || p.includes("ipad") || p.includes("harmony") || p.includes("ohos")) {
    return false;
  }
  return p.includes("win") || p.includes("mac") || p.includes("darwin") || p.includes("linux");
}

export function isDesktopTargetSecondDisplayEligible(
  target: RemoteTargetSummary | null | undefined
): boolean {
  if (!target) return false;
  const kind = target.capabilities.node_kind;
  if (isExcludedNonDesktopKind(kind)) return false;
  if (target.capabilities.android?.supports_vm_lifecycle) return false;
  const isDesktopKind = DESKTOP_NODE_KINDS.has(kind) || Boolean(target.capabilities.desktop);
  if (!isDesktopKind) return false;
  return target.capabilities.desktop?.supports_virtual_display !== false;
}

export function isConnectedHostSecondDisplayEligible(host: ConnectedHostView): boolean {
  if (!isDesktopOsName(host.host_platform)) return false;
  if (
    host.targets.some(
      (tg) =>
        tg.capabilities.node_kind === "kuku_vm_instance" ||
        tg.capabilities.android?.supports_vm_lifecycle
    )
  ) {
    return false;
  }
  if (host.targets.length === 0) {
    return true;
  }
  return host.targets.some((tg) => isDesktopTargetSecondDisplayEligible(tg));
}

export function isMeshNodeSecondDisplayEligible(node: MeshNodeSummary): boolean {
  if (isExcludedNonDesktopKind(node.node_kind)) return false;
  if (!isDesktopOsName(node.os_platform)) return false;
  if (
    node.targets.some(
      (tg) =>
        tg.capabilities.node_kind === "kuku_vm_instance" ||
        tg.capabilities.android?.supports_vm_lifecycle
    )
  ) {
    return false;
  }
  if (node.targets.length > 0) {
    return node.targets.some((tg) => isDesktopTargetSecondDisplayEligible(tg));
  }
  return DESKTOP_NODE_KINDS.has(node.node_kind);
}

export function buildEligibleSecondDisplayHosts(
  hosts: ConnectedHostView[],
  cloudNodes: MeshNodeSummary[],
  selfDeviceId?: string | null
): WirelessDesktopHostOption[] {
  const out: WirelessDesktopHostOption[] = [];
  const seen = new Set<string>();

  for (const h of hosts) {
    if (!h.connected) continue;
    if (selfDeviceId && h.host_id === selfDeviceId) continue;
    if (!isConnectedHostSecondDisplayEligible(h)) continue;
    seen.add(h.host_id);
    const primary = h.targets.find((tg) => isDesktopTargetSecondDisplayEligible(tg)) ?? h.targets[0];
    const readyRaw = primary?.capabilities.desktop?.virtual_display_ready;
    out.push({
      id: h.host_id,
      name: h.host_name,
      osPlatform: h.host_platform,
      online: true,
      connectedHost: h,
      virtualDisplayReady: readyRaw === undefined ? null : readyRaw,
      supportsHideHostCursor: primary?.capabilities.desktop?.supports_hide_host_cursor !== false,
    });
  }

  for (const n of cloudNodes) {
    if (seen.has(n.device_id)) continue;
    if (selfDeviceId && n.device_id === selfDeviceId) continue;
    if (!n.online || n.krp_port <= 0) continue;
    if (!isMeshNodeSecondDisplayEligible(n)) continue;
    seen.add(n.device_id);
    const primary = n.targets.find((tg) => isDesktopTargetSecondDisplayEligible(tg)) ?? n.targets[0];
    const readyRaw = primary?.capabilities.desktop?.virtual_display_ready;
    out.push({
      id: n.device_id,
      name: n.display_name,
      osPlatform: n.os_platform,
      online: n.online,
      cloudNode: n,
      virtualDisplayReady: readyRaw === undefined ? null : readyRaw,
      supportsHideHostCursor: primary?.capabilities.desktop?.supports_hide_host_cursor !== false,
    });
  }

  return out;
}

export function shouldAutoEnableHiDpi(isMacHost = false): boolean {
  if (isMacHost) return true;
  if (typeof window === "undefined") return true;
  return (window.devicePixelRatio || 1) >= 1.25;
}

export function computeMatchedSecondDisplayResolution(isMacHost = false): {
  width: number;
  height: number;
  hiDpi: boolean;
} {
  if (typeof window === "undefined" || !window.screen) {
    return { width: 1920, height: 1080, hiDpi: shouldAutoEnableHiDpi(isMacHost) };
  }
  const dpr = Math.min(4, Math.max(1, window.devicePixelRatio || 1));
  const rawW = Math.max(window.screen.width || 1280, window.screen.height || 720) * dpr;
  const rawH = Math.min(window.screen.width || 1280, window.screen.height || 720) * dpr;
  let w = rawW;
  let h = rawH;
  if (w > 3840 || h > 2400) {
    const scale = Math.min(3840 / w, 2400 / h);
    w *= scale;
    h *= scale;
  }
  const evenW = Math.max(1280, Math.min(3840, Math.round(w / 2) * 2));
  const evenH = Math.max(720, Math.min(2400, Math.round(h / 2) * 2));
  return { width: evenW, height: evenH, hiDpi: shouldAutoEnableHiDpi(isMacHost) };
}

export interface WirelessSecondDisplayLaunchParams {
  option: WirelessDesktopHostOption;
  width: number;
  height: number;
  refreshRate: number;
  hiDpi: boolean;
  touchMode: DesktopTouchMode;
  hidePhysicalCursor: boolean;
}

interface WirelessSecondDisplayModalProps {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  options: WirelessDesktopHostOption[];
  initialHostId?: string | null;
  isMobile: boolean;
  busy: boolean;
  onEnableAndConnect: (params: WirelessSecondDisplayLaunchParams) => Promise<void> | void;
}

export function WirelessSecondDisplayModal(props: WirelessSecondDisplayModalProps) {
  const { open, onClose, t, options, initialHostId, isMobile, busy, onEnableAndConnect } = props;

  const matched = useMemo(() => computeMatchedSecondDisplayResolution(), []);
  const [selectedHostId, setSelectedHostId] = useState<string>("");
  const [presetKey, setPresetKey] = useState<"match" | "1080p" | "1440p">("match");
  const [refreshRate, setRefreshRate] = useState<60 | 120>(60);
  const [hiDpi, setHiDpi] = useState<boolean>(matched.hiDpi);
  const [hiDpiTouched, setHiDpiTouched] = useState<boolean>(false);
  const [touchMode, setTouchMode] = useState<DesktopTouchMode>(isMobile ? "touch" : "trackpad");
  const [hidePhysicalCursor, setHidePhysicalCursor] = useState<boolean>(false);

  useEffect(() => {
    if (!open) return;
    if (initialHostId && options.some((o) => o.id === initialHostId)) {
      setSelectedHostId(initialHostId);
    } else if (!options.some((o) => o.id === selectedHostId)) {
      setSelectedHostId(options[0]?.id ?? "");
    }
  }, [open, initialHostId, options, selectedHostId]);

  useEffect(() => {
    if (!open || hiDpiTouched) return;
    const opt = options.find((o) => o.id === selectedHostId) ?? options[0] ?? null;
    const isMacOpt = Boolean(
      opt && /mac|darwin/i.test(opt.osPlatform)
    );
    setHiDpi(shouldAutoEnableHiDpi(isMacOpt));
  }, [open, hiDpiTouched, options, selectedHostId]);

  if (!open) return null;

  const selectedOption = options.find((o) => o.id === selectedHostId) ?? options[0] ?? null;
  const resolvedDims =
    presetKey === "1080p"
      ? { width: 1920, height: 1080 }
      : presetKey === "1440p"
      ? { width: 2560, height: 1440 }
      : { width: matched.width, height: matched.height };
  const isWindowsHost = Boolean(
    selectedOption && selectedOption.osPlatform.toLowerCase().includes("win")
  );
  const isNotReady = selectedOption?.virtualDisplayReady === false;

  return (
    <div
      className="kr-modal-backdrop"
      style={{ zIndex: 86 }}
      onClick={() => {
        if (!busy) onClose();
      }}
    >
      <div
        className="kr-card kr-second-display-modal"
        onClick={(e) => e.stopPropagation()}
        style={{
          width: "min(460px, calc(100vw - 24px))",
          display: "flex",
          flexDirection: "column",
          gap: 14,
          padding: "18px 18px 16px",
          borderRadius: 16,
        }}
      >
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 12 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
            <span
              style={{
                width: 38,
                height: 38,
                borderRadius: 11,
                background: "var(--accent-soft)",
                border: "1px solid var(--accent-border)",
                color: "var(--accent-text)",
                display: "inline-flex",
                alignItems: "center",
                justifyContent: "center",
                flexShrink: 0,
              }}
            >
              <WirelessSecondDisplayIcon size={20} />
            </span>
            <div style={{ minWidth: 0 }}>
              <div style={{ fontSize: 16, fontWeight: 700, color: "var(--text-strong)" }}>
                {t("secondDisplay.title")}
              </div>
              <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2, lineHeight: 1.45 }}>
                {t("secondDisplay.subtitle")}
              </div>
            </div>
          </div>
          <button
            type="button"
            className="kr-modal-close-btn"
            aria-label={t("common.cancel")}
            disabled={busy}
            onClick={onClose}
          >
            ✕
          </button>
        </div>

        {options.length === 0 ? (
          <div
            style={{
              padding: "14px 12px",
              borderRadius: 12,
              border: "1px solid var(--border-subtle)",
              background: "var(--bg-subbox)",
              fontSize: 12.5,
              color: "var(--text-secondary)",
              lineHeight: 1.55,
            }}
          >
            {t("secondDisplay.noDesktopHint")}
          </div>
        ) : (
          <>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <label style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                {t("secondDisplay.hostLabel")}
              </label>
              <select
                className="kr-input"
                aria-label={t("secondDisplay.hostLabel")}
                value={selectedOption?.id ?? ""}
                disabled={busy}
                onChange={(e) => setSelectedHostId(e.target.value)}
              >
                {options.map((opt) => (
                  <option key={opt.id} value={opt.id}>
                    {opt.name} ({opt.osPlatform})
                  </option>
                ))}
              </select>
            </div>

            {isNotReady && (
              <div
                style={{
                  padding: "10px 12px",
                  borderRadius: 11,
                  border: isWindowsHost
                    ? "1px solid var(--accent-border)"
                    : "1px solid rgba(245, 158, 11, 0.45)",
                  background: isWindowsHost
                    ? "var(--accent-soft)"
                    : "rgba(245, 158, 11, 0.12)",
                  fontSize: 12,
                  color: "var(--text-primary)",
                  lineHeight: 1.5,
                }}
              >
                <div
                  style={{
                    fontWeight: 700,
                    color: isWindowsHost ? "var(--accent-text)" : "#f59e0b",
                    marginBottom: 3,
                  }}
                >
                  {isWindowsHost
                    ? t("secondDisplay.driverAutoSetupTitle")
                    : t("secondDisplay.driverNoticeTitle")}
                </div>
                <div>
                  {isWindowsHost
                    ? t("secondDisplay.driverNoticeWindows")
                    : t("secondDisplay.driverNoticeGeneric")}
                </div>
              </div>
            )}

            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                {t("secondDisplay.resolutionLabel")}
              </span>
              <div style={{ display: "grid", gridTemplateColumns: "repeat(3, minmax(0, 1fr))", gap: 6 }}>
                <button
                  type="button"
                  className={`kr-btn ${presetKey === "match" ? "primary" : ""}`}
                  style={{ height: "auto", minHeight: 40, padding: "6px 6px", flexDirection: "column", gap: 2, fontSize: 11.5 }}
                  onClick={() => setPresetKey("match")}
                >
                  <span>{t("secondDisplay.presetMatchDevice")}</span>
                  <span style={{ fontSize: 10.5, opacity: 0.85 }}>
                    {matched.width}×{matched.height}
                  </span>
                </button>
                <button
                  type="button"
                  className={`kr-btn ${presetKey === "1080p" ? "primary" : ""}`}
                  style={{ height: "auto", minHeight: 40, padding: "6px 6px", flexDirection: "column", gap: 2, fontSize: 11.5 }}
                  onClick={() => setPresetKey("1080p")}
                >
                  <span>1080P</span>
                  <span style={{ fontSize: 10.5, opacity: 0.85 }}>1920×1080</span>
                </button>
                <button
                  type="button"
                  className={`kr-btn ${presetKey === "1440p" ? "primary" : ""}`}
                  style={{ height: "auto", minHeight: 40, padding: "6px 6px", flexDirection: "column", gap: 2, fontSize: 11.5 }}
                  onClick={() => setPresetKey("1440p")}
                >
                  <span>2K</span>
                  <span style={{ fontSize: 10.5, opacity: 0.85 }}>2560×1440</span>
                </button>
              </div>
            </div>

            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                  {t("secondDisplay.refreshRateLabel")}
                </span>
                <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                  <button
                    type="button"
                    className={`kr-btn ${refreshRate === 60 ? "primary" : ""}`}
                    style={{ height: 34, fontSize: 12 }}
                    onClick={() => setRefreshRate(60)}
                  >
                    60Hz
                  </button>
                  <button
                    type="button"
                    className={`kr-btn ${refreshRate === 120 ? "primary" : ""}`}
                    style={{ height: 34, fontSize: 12 }}
                    onClick={() => setRefreshRate(120)}
                  >
                    120Hz
                  </button>
                </div>
              </div>

              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span style={{ fontSize: 12, fontWeight: 600, color: "var(--text-secondary)" }}>
                  {t("secondDisplay.pointerModeLabel")}
                </span>
                <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
                  <button
                    type="button"
                    className={`kr-btn ${touchMode === "touch" ? "primary" : ""}`}
                    style={{ height: 34, fontSize: 12 }}
                    onClick={() => setTouchMode("touch")}
                  >
                    {t("secondDisplay.modeTouch")}
                  </button>
                  <button
                    type="button"
                    className={`kr-btn ${touchMode === "trackpad" ? "primary" : ""}`}
                    style={{ height: 34, fontSize: 12 }}
                    onClick={() => setTouchMode("trackpad")}
                  >
                    {t("secondDisplay.modeAbsolute")}
                  </button>
                </div>
              </div>
            </div>

            <div
              style={{
                display: "flex",
                flexDirection: "column",
                gap: 8,
                padding: "10px 12px",
                borderRadius: 11,
                border: "1px solid var(--border-subtle)",
                background: "var(--bg-subbox)",
              }}
            >
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 10,
                  fontSize: 12.5,
                  cursor: "pointer",
                }}
              >
                <span>{t("secondDisplay.hiDpiLabel")}</span>
                <input
                  type="checkbox"
                  checked={hiDpi}
                  onChange={(e) => {
                    setHiDpiTouched(true);
                    setHiDpi(e.target.checked);
                  }}
                  style={{ width: 16, height: 16, accentColor: "var(--accent)" }}
                />
              </label>

              {selectedOption?.supportsHideHostCursor && (
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                    fontSize: 12.5,
                    cursor: "pointer",
                  }}
                >
                  <span>{t("secondDisplay.hideHostCursorLabel")}</span>
                  <input
                    type="checkbox"
                    checked={hidePhysicalCursor}
                    onChange={(e) => setHidePhysicalCursor(e.target.checked)}
                    style={{ width: 16, height: 16, accentColor: "var(--accent)" }}
                  />
                </label>
              )}
            </div>
          </>
        )}

        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 2 }}>
          <button
            type="button"
            className="kr-btn"
            disabled={busy}
            onClick={onClose}
          >
            {t("common.cancel")}
          </button>
          {selectedOption && (
            <button
              type="button"
              className="kr-btn primary"
              disabled={busy}
              onClick={() => {
                void onEnableAndConnect({
                  option: selectedOption,
                  width: resolvedDims.width,
                  height: resolvedDims.height,
                  refreshRate,
                  hiDpi,
                  touchMode,
                  hidePhysicalCursor,
                });
              }}
            >
              {busy
                ? isWindowsHost && isNotReady
                  ? t("secondDisplay.installingConnectingBtn")
                  : t("secondDisplay.connectingBtn")
                : t("secondDisplay.enableConnectBtn")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
