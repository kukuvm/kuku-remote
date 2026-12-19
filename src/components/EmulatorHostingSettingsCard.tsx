import { useCallback, useEffect, useState } from "react";
import { RefreshCw, Smartphone } from "lucide-react";

import { remoteApi } from "../api/remote";
import { useI18n } from "../i18n";
import type { EmulatorHostingStatusView } from "../types/remote";
import { Button } from "./ui/button";
import { Card } from "./ui/card";
import { Switch } from "./ui/switch";

interface EmulatorHostingSettingsCardProps {
  onShowToast?: (msg: string) => void;
}

export function EmulatorHostingSettingsCard({
  onShowToast,
}: EmulatorHostingSettingsCardProps) {
  const { t } = useI18n();
  const [status, setStatus] = useState<EmulatorHostingStatusView | null>(null);
  const [busy, setBusy] = useState(false);

  const loadStatus = useCallback(async () => {
    try {
      const view = await remoteApi.getLocalEmulatorHostingStatus();
      setStatus(view);
    } catch {
      // Non-agent / unsupported platforms silently omit the card
    }
  }, []);

  useEffect(() => {
    void loadStatus();
  }, [loadStatus]);

  if (!status || !status.supported) {
    return null;
  }

  const updateSettings = async (patch: {
    enabled?: boolean;
    allowGuestControl?: boolean;
    hiddenTargetIds?: string[];
  }) => {
    setBusy(true);
    try {
      const next = await remoteApi.setLocalEmulatorHostingSettings(patch);
      setStatus(next);
    } catch (err) {
      onShowToast?.(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRescan = async () => {
    setBusy(true);
    try {
      const next = await remoteApi.rescanLocalEmulators();
      setStatus(next);
      onShowToast?.(
        t("emulator.rescanDoneToast", { count: next.instances.length })
      );
    } catch (err) {
      onShowToast?.(String(err));
    } finally {
      setBusy(false);
    }
  };

  const toggleHidden = (targetId: string, currentlyHidden: boolean) => {
    const curHidden = status.instances
      .filter((i) => i.hidden)
      .map((i) => i.target_id);
    const nextHidden = currentlyHidden
      ? curHidden.filter((id) => id !== targetId)
      : Array.from(new Set([...curHidden, targetId]));
    void updateSettings({ hiddenTargetIds: nextHidden });
  };

  return (
    <Card
      id="sec-sec-emulator-hosting"
      data-settings-anchor="sec-sec-emulator-hosting"
      className="overflow-visible p-5 shadow-none"
      style={{ display: "flex", flexDirection: "column", gap: 12 }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Smartphone className="size-4 text-primary" aria-hidden="true" />
          <div style={{ fontSize: 14, fontWeight: 700, color: "var(--text-strong)" }}>
            {t("emulator.settingsTitle")}
          </div>
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="kr-btn"
          disabled={busy || !status.enabled}
          onClick={() => void handleRescan()}
          style={{ height: 28, fontSize: 11.5, gap: 5 }}
        >
          <RefreshCw
            className={`size-3.5 ${busy ? "animate-spin" : ""}`}
            aria-hidden="true"
          />
          <span>{t("emulator.rescanBtn")}</span>
        </Button>
      </div>

      <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.5 }}>
        {t("emulator.settingsDesc")}
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          padding: "8px 10px",
          borderRadius: 10,
          background: "var(--surface-muted, rgba(127,127,127,0.06))",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ fontSize: 13, fontWeight: 600 }}>
            {t("emulator.enableToggleTitle")}
          </span>
          <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            {t("emulator.enableToggleHint")}
          </span>
        </div>
        <Switch
          checked={status.enabled}
          disabled={busy}
          onCheckedChange={(checked) => void updateSettings({ enabled: checked })}
        />
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          padding: "8px 10px",
          borderRadius: 10,
          background: "var(--surface-muted, rgba(127,127,127,0.06))",
          opacity: status.enabled ? 1 : 0.55,
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ fontSize: 13, fontWeight: 600 }}>
            {t("emulator.guestToggleTitle")}
          </span>
          <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            {t("emulator.guestToggleHint")}
          </span>
        </div>
        <Switch
          checked={status.allow_guest_control}
          disabled={busy || !status.enabled}
          onCheckedChange={(checked) =>
            void updateSettings({ allowGuestControl: checked })
          }
        />
      </div>

      {status.enabled && (
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              fontSize: 12,
              color: "var(--text-secondary)",
            }}
          >
            <span>
              {t("emulator.detectedCountLabel", {
                count: status.instances.length,
              })}
            </span>
            <span>
              {status.adb_available
                ? t("emulator.adbReadyBadge")
                : t("emulator.adbMissingBadge")}
            </span>
          </div>

          {status.instances.length === 0 ? (
            <div
              style={{
                fontSize: 12,
                color: "var(--text-muted)",
                padding: "10px 12px",
                borderRadius: 10,
                border: "1px dashed var(--border)",
              }}
            >
              {t("emulator.emptyDetectedHint")}
            </div>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {status.instances.map((inst) => {
                const isLive = inst.status === "online" || inst.status === "running";
                return (
                  <div
                    key={inst.target_id}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 10,
                      padding: "8px 10px",
                      borderRadius: 10,
                      border: "1px solid var(--border)",
                    }}
                  >
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          fontSize: 13,
                          fontWeight: 600,
                        }}
                      >
                        <span className="truncate">{inst.name}</span>
                        <span
                          className={`kr-status-pill ${isLive ? "online" : "offline"}`}
                          style={{ fontSize: 10.5 }}
                        >
                          {isLive
                            ? t("emulator.statusOnline")
                            : inst.status === "starting"
                              ? t("emulator.statusStarting")
                              : t("emulator.statusStopped")}
                        </span>
                      </div>
                      <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                        {inst.brand} · #{inst.instance_id} · {inst.resolution[0]}×
                        {inst.resolution[1]}
                        {inst.adb_serial ? ` · ${inst.adb_serial}` : ""}
                      </div>
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                      <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                        {inst.hidden
                          ? t("emulator.hiddenLabel")
                          : t("emulator.exposedLabel")}
                      </span>
                      <Switch
                        checked={!inst.hidden}
                        disabled={busy}
                        onCheckedChange={() =>
                          toggleHidden(inst.target_id, inst.hidden)
                        }
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}
    </Card>
  );
}
