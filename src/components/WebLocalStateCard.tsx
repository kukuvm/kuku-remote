import { useRef, useState } from "react";
import { isWebControllerRuntime } from "../api/remote";
import {
  exportWebLocalSettingsJson,
  getOrCreateWebDeviceIdentity,
  getWebEphemeralLoginMode,
  getWebTransportMode,
  importWebLocalSettingsJson,
  resetPinnedHostIdentities,
  setWebEphemeralLoginMode,
  setWebTransportMode,
  type WebTransportMode,
  wipeAllWebLocalData,
} from "../web-runtime/webLocalStorage";
import { syncWebSignalTransportMode } from "../web-runtime/webControllerRuntime";

export function WebLoginPersistenceToggle(props: {
  t: (key: string, params?: Record<string, string | number>) => string;
}) {
  const { t } = props;
  const [ephemeral, setEphemeral] = useState<boolean>(() => getWebEphemeralLoginMode());

  if (!isWebControllerRuntime()) return null;

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 6,
        padding: "8px 10px",
        borderRadius: 8,
        background: "var(--bg-elevated)",
        border: "1px solid var(--border-subtle)",
      }}
    >
      <label
        style={{
          display: "flex",
          alignItems: "center",
          gap: 7,
          fontSize: 12,
          cursor: "pointer",
        }}
      >
        <input
          type="radio"
          name="kuku-web-persist-mode"
          checked={!ephemeral}
          onChange={() => {
            setWebEphemeralLoginMode(false);
            setEphemeral(false);
          }}
        />
        <span>{t("webLocal.rememberLoginLabel")}</span>
      </label>
      <label
        style={{
          display: "flex",
          alignItems: "center",
          gap: 7,
          fontSize: 12,
          cursor: "pointer",
          color: "var(--text-secondary)",
        }}
      >
        <input
          type="radio"
          name="kuku-web-persist-mode"
          checked={ephemeral}
          onChange={() => {
            setWebEphemeralLoginMode(true);
            setEphemeral(true);
          }}
        />
        <span>{t("webLocal.ephemeralLoginLabel")}</span>
      </label>
    </div>
  );
}

export function WebLocalStateCard(props: {
  t: (key: string, params?: Record<string, string | number>) => string;
  onAfterWipe?: () => void;
}) {
  const { t, onAfterWipe } = props;
  const [ephemeral, setEphemeral] = useState<boolean>(() => getWebEphemeralLoginMode());
  const [transportMode, setTransportModeState] = useState<WebTransportMode>(() =>
    getWebTransportMode()
  );
  const [statusMsg, setStatusMsg] = useState<string>("");
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  if (!isWebControllerRuntime()) return null;

  const dev = getOrCreateWebDeviceIdentity();

  const handleExport = () => {
    const json = exportWebLocalSettingsJson();
    const blob = new Blob([json], { type: "application/json;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `kuku-web-remote-settings-${new Date().toISOString().slice(0, 10)}.json`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  };

  return (
    <div className="kr-card" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <span style={{ fontSize: 14.5, fontWeight: 700 }}>{t("webLocal.cardTitle")}</span>
        <span className={`kr-status-pill ${ephemeral ? "" : "online"}`}>
          {ephemeral ? t("webLocal.modeEphemeral") : t("webLocal.modePersistent")}
        </span>
      </div>
      <div style={{ fontSize: 12, color: "var(--text-secondary)", lineHeight: 1.55 }}>
        {t("webLocal.cardDesc")}
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          padding: "8px 10px",
          borderRadius: 8,
          background: "var(--bg-elevated)",
          border: "1px solid var(--border-subtle)",
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
            {t("webLocal.deviceIdLabel")}
          </span>
          <code style={{ fontSize: 12, fontFamily: "ui-monospace, SFMono-Regular, monospace" }}>
            {dev.device_id}
          </code>
        </div>
        <button
          type="button"
          className="kr-btn"
          style={{ fontSize: 12 }}
          onClick={() => {
            const next = !ephemeral;
            setWebEphemeralLoginMode(next);
            setEphemeral(next);
          }}
        >
          {ephemeral ? t("webLocal.switchToPersistent") : t("webLocal.switchToEphemeral")}
        </button>
      </div>

      <div
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 8,
          padding: "10px 12px",
          borderRadius: 8,
          background: "var(--bg-elevated)",
          border: "1px solid var(--border-subtle)",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
          <span style={{ fontSize: 12.5, fontWeight: 700 }}>{t("webLocal.transportTitle")}</span>
          <span style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.5 }}>
            {t("webLocal.transportDesc")}
          </span>
        </div>
        <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
          {(
            [
              ["auto", t("webLocal.transportAuto")],
              ["https_stream", t("webLocal.transportHttpsStream")],
              ["https_poll", t("webLocal.transportHttpsPoll")],
            ] as Array<[WebTransportMode, string]>
          ).map(([modeKey, label]) => {
            const active = transportMode === modeKey;
            return (
              <button
                key={modeKey}
                type="button"
                className={`kr-btn ${active ? "primary" : ""}`}
                style={{ fontSize: 12 }}
                onClick={() => {
                  const saved = setWebTransportMode(modeKey);
                  setTransportModeState(saved);
                  syncWebSignalTransportMode();
                  setStatusMsg(t("webLocal.transportSwitchedToast", { mode: label }));
                }}
              >
                {label}
              </button>
            );
          })}
        </div>
      </div>

      <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
        <button type="button" className="kr-btn" style={{ fontSize: 12 }} onClick={handleExport}>
          {t("webLocal.exportBtn")}
        </button>
        <button
          type="button"
          className="kr-btn"
          style={{ fontSize: 12 }}
          onClick={() => fileInputRef.current?.click()}
        >
          {t("webLocal.importBtn")}
        </button>
        <button
          type="button"
          className="kr-btn"
          style={{ fontSize: 12 }}
          onClick={() => {
            const cleared = resetPinnedHostIdentities();
            setStatusMsg(t("webLocal.hostKeysResetToast", { count: cleared }));
          }}
        >
          {t("webLocal.resetHostKeysBtn")}
        </button>
        <button
          type="button"
          className="kr-btn"
          style={{
            fontSize: 12,
            color: "var(--danger, #ef4444)",
            borderColor: "rgba(239, 68, 68, 0.45)",
          }}
          onClick={() => {
            if (!window.confirm(t("webLocal.wipeConfirm"))) return;
            void wipeAllWebLocalData().then(() => {
              setStatusMsg(t("webLocal.wipedToast"));
              onAfterWipe?.();
              window.location.reload();
            });
          }}
        >
          {t("webLocal.wipeAllBtn")}
        </button>
        <input
          ref={fileInputRef}
          type="file"
          accept="application/json,.json"
          style={{ display: "none" }}
          onChange={(e) => {
            const file = e.target.files?.[0];
            e.target.value = "";
            if (!file) return;
            void file
              .text()
              .then((txt) => {
                importWebLocalSettingsJson(txt);
                setStatusMsg(t("webLocal.importedToast"));
              })
              .catch((err) => {
                setStatusMsg(err instanceof Error ? err.message : String(err));
              });
          }}
        />
      </div>
      {statusMsg && (
        <div style={{ fontSize: 12, color: "var(--accent-text, #60a5fa)" }}>{statusMsg}</div>
      )}
    </div>
  );
}
