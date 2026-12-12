import { useCallback, useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { copyTextSafe, isWebControllerRuntime } from "../api/remote";
import type { RelayLinkMode } from "../types/remote";

export type RelayDeployMode = "systemd" | "docker" | "upgrade";
export type RelayScriptMirror = "cn" | "github";

const DEFAULT_RELAY_PORT = "17690";
const CN_RELAY_SCRIPT_BASE = "https://downloads.kukuvm.com/kuku-relay";
const GITHUB_RELAY_SCRIPT_BASE =
  "https://raw.githubusercontent.com/kukuvm/kuku-relay/main/scripts";

/**
 * Validates an Access Key against `kuku-relay/scripts/install.sh` (`validate_access_key`):
 * 8..=256 ASCII characters matching `^[A-Za-z0-9._:@+=/-]+$`, zero shell metacharacters.
 */
function isValidRelayScriptKey(raw: string): boolean {
  if (raw.length < 8 || raw.length > 256) return false;
  return /^[A-Za-z0-9._:@+=/-]+$/.test(raw);
}

function parseValidPort(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^[0-9]+$/.test(trimmed)) return null;
  const num = Number(trimmed);
  if (!Number.isInteger(num) || num < 1 || num > 65535) return null;
  return num;
}

function generateRandomRelayKey(): string {
  const bytes = new Uint8Array(16);
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `kuku_${hex}`;
}

export interface SelfHostedRelayQuickDeployCardProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  language?: string;
  syncedAccessKey?: string;
  onSyncAccessKey?: (nextKey: string) => void;
  onShowToast?: (msg: string) => void;
  compact?: boolean;
}

/**
 * Reusable one-click deployment command generator for open-source `kuku-relay`
 * (`docs/08-KUKU-REMOTE-ARCHITECTURE.md` & `docs/kuku-self-hosted-relay/maintenance.md`).
 */
export function SelfHostedRelayQuickDeployCard(props: SelfHostedRelayQuickDeployCardProps) {
  const {
    t,
    language = "zh-CN",
    syncedAccessKey = "",
    onSyncAccessKey,
    onShowToast,
    compact = false,
  } = props;

  const [deployMode, setDeployMode] = useState<RelayDeployMode>("systemd");
  const [mirror, setMirror] = useState<RelayScriptMirror>(() =>
    language.toLowerCase().startsWith("zh-cn") ? "cn" : "github"
  );
  const [portInput, setPortInput] = useState<string>(DEFAULT_RELAY_PORT);
  const [publicPortInput, setPublicPortInput] = useState<string>("");
  const [embedKey, setEmbedKey] = useState<boolean>(false);
  const [copiedJustNow, setCopiedJustNow] = useState<boolean>(false);

  useEffect(() => {
    setMirror(language.toLowerCase().startsWith("zh-cn") ? "cn" : "github");
  }, [language]);

  const effectivePort = parseValidPort(portInput) ?? 17690;
  const effectivePublicPort = parseValidPort(publicPortInput);
  const trimmedKey = syncedAccessKey.trim();
  const keyValidForScript = isValidRelayScriptKey(trimmedKey);

  const generatedCommand = useMemo(() => {
    const base = mirror === "cn" ? CN_RELAY_SCRIPT_BASE : GITHUB_RELAY_SCRIPT_BASE;
    if (deployMode === "upgrade") {
      return `curl -fsSL ${base}/upgrade.sh | sudo bash`;
    }
    const args: string[] = ["--port", String(effectivePort)];
    if (effectivePublicPort && effectivePublicPort !== effectivePort) {
      args.push("--public-port", String(effectivePublicPort));
    }
    args.push("--self-hosted");
    if (embedKey && keyValidForScript) {
      args.push("--key", trimmedKey);
    }
    if (deployMode === "systemd") {
      args.push("--systemd");
      return `curl -fsSL ${base}/install.sh | sudo bash -s -- ${args.join(" ")}`;
    }
    args.push("--pull");
    return `curl -fsSL ${base}/docker-start.sh | bash -s -- ${args.join(" ")}`;
  }, [deployMode, mirror, effectivePort, effectivePublicPort, embedKey, keyValidForScript, trimmedKey]);

  const handleCopyCommand = useCallback(() => {
    void copyTextSafe(generatedCommand).then((ok) => {
      if (ok) {
        setCopiedJustNow(true);
        onShowToast?.(t("relayDeploy.copiedToast"));
      }
    });
  }, [generatedCommand, onShowToast, t]);

  useEffect(() => {
    if (!copiedJustNow) return;
    const timer = window.setTimeout(() => setCopiedJustNow(false), 2000);
    return () => window.clearTimeout(timer);
  }, [copiedJustNow]);

  const handleGenerateAndSyncKey = useCallback(() => {
    const nextKey = generateRandomRelayKey();
    setEmbedKey(true);
    onSyncAccessKey?.(nextKey);
    onShowToast?.(t("relayDeploy.keyGeneratedToast"));
  }, [onShowToast, onSyncAccessKey, t]);

  return (
    <div
      style={{
        padding: compact ? "10px 11px" : "12px 13px",
        borderRadius: 10,
        background: "var(--bg-elevated)",
        border: "1px solid var(--border-subtle)",
        display: "flex",
        flexDirection: "column",
        gap: 8,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div style={{ fontSize: compact ? 12.5 : 13.5, fontWeight: 700, color: "var(--text-strong)" }}>
          {t("relayDeploy.cardTitle")}
        </div>
        <a
          href="https://github.com/kukuvm/kuku-relay"
          target="_blank"
          rel="noopener noreferrer"
          style={{
            fontSize: 11,
            fontWeight: 600,
            color: "var(--accent)",
            textDecoration: "none",
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
          }}
        >
          github.com/kukuvm/kuku-relay ↗
        </a>
      </div>

      <div style={{ fontSize: 11.5, color: "var(--text-secondary)", lineHeight: 1.45 }}>
        {t("relayDeploy.cardDesc")}
      </div>

      {/* Mode Tabs: systemd | Docker | Manual Upgrade */}
      <div style={{ display: "grid", gridTemplateColumns: "repeat(3, 1fr)", gap: 6 }}>
        {(
          [
            ["systemd", "relayDeploy.modeSystemd"],
            ["docker", "relayDeploy.modeDocker"],
            ["upgrade", "relayDeploy.modeUpgrade"],
          ] as const
        ).map(([mKey, labelKey]) => (
          <button
            key={mKey}
            type="button"
            className={`kr-btn ${deployMode === mKey ? "primary" : ""}`}
            style={{ fontSize: 11.5, padding: "0 6px", height: 30, minHeight: 30 }}
            onClick={() => setDeployMode(mKey)}
          >
            {t(labelKey)}
          </button>
        ))}
      </div>

      {/* Script Mirror Toggle */}
      <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 6 }}>
        <button
          type="button"
          className={`kr-btn ${mirror === "cn" ? "primary" : ""}`}
          style={{ fontSize: 11.5, height: 28, minHeight: 28 }}
          onClick={() => setMirror("cn")}
        >
          {t("relayDeploy.mirrorCn")}
        </button>
        <button
          type="button"
          className={`kr-btn ${mirror === "github" ? "primary" : ""}`}
          style={{ fontSize: 11.5, height: 28, minHeight: 28 }}
          onClick={() => setMirror("github")}
        >
          {t("relayDeploy.mirrorGithub")}
        </button>
      </div>

      {deployMode !== "upgrade" && (
        <>
          <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 8 }}>
            <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
              <span style={{ fontSize: 11, fontWeight: 600, color: "var(--text-secondary)" }}>
                {t("relayDeploy.portLabel")}
              </span>
              <input
                className="kr-input"
                style={{ height: 32, minHeight: 32, fontSize: 12.5 }}
                inputMode="numeric"
                value={portInput}
                onChange={(e) => setPortInput(e.target.value.replace(/[^0-9]/g, "").slice(0, 5))}
                placeholder="17690"
              />
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 3 }}>
              <span style={{ fontSize: 11, fontWeight: 600, color: "var(--text-secondary)" }}>
                {t("relayDeploy.publicPortLabel")}
              </span>
              <input
                className="kr-input"
                style={{ height: 32, minHeight: 32, fontSize: 12.5 }}
                inputMode="numeric"
                value={publicPortInput}
                onChange={(e) =>
                  setPublicPortInput(e.target.value.replace(/[^0-9]/g, "").slice(0, 5))
                }
                placeholder={t("relayDeploy.publicPortPlaceholder")}
              />
            </div>
          </div>

          {onSyncAccessKey && (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
                flexWrap: "wrap",
              }}
            >
              <label
                style={{
                  display: "inline-flex",
                  alignItems: "center",
                  gap: 6,
                  fontSize: 11.5,
                  color: "var(--text-secondary)",
                  cursor: "pointer",
                  userSelect: "none",
                }}
              >
                <input
                  type="checkbox"
                  checked={embedKey && keyValidForScript}
                  onChange={(e) => {
                    const want = e.target.checked;
                    if (want && !keyValidForScript) {
                      handleGenerateAndSyncKey();
                    } else {
                      setEmbedKey(want);
                    }
                  }}
                />
                <span>{t("relayDeploy.embedKeyToggle")}</span>
              </label>
              <button
                type="button"
                className="kr-btn"
                style={{ height: 26, minHeight: 26, padding: "0 9px", fontSize: 11 }}
                onClick={handleGenerateAndSyncKey}
              >
                {t("relayDeploy.generateKeyBtn")}
              </button>
            </div>
          )}

          {embedKey && trimmedKey.length > 0 && !keyValidForScript && (
            <div style={{ fontSize: 11, color: "var(--danger, #ef4444)" }}>
              {t("relayDeploy.invalidKeyHint")}
            </div>
          )}
        </>
      )}

      {/* Command Terminal Box */}
      <div
        style={{
          padding: "10px 11px",
          borderRadius: 9,
          background: "#0f172a",
          border: "1px solid var(--accent-border)",
          color: "#e2e8f0",
          fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
          fontSize: 11.5,
          lineHeight: 1.55,
          wordBreak: "break-all",
          userSelect: "all",
        }}
      >
        {generatedCommand}
      </div>

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <span style={{ fontSize: 11, color: "var(--text-muted)", lineHeight: 1.4, flex: 1, minWidth: 180 }}>
          {deployMode === "upgrade"
            ? t("relayDeploy.upgradeHint")
            : t("relayDeploy.firewallHint", { port: effectivePublicPort ?? effectivePort })}
        </span>
        <button
          type="button"
          className="kr-btn primary"
          style={{ flexShrink: 0 }}
          onClick={handleCopyCommand}
        >
          {copiedJustNow ? `✓ ${t("relayDeploy.copiedBtn")}` : t("relayDeploy.copyCmdBtn")}
        </button>
      </div>
    </div>
  );
}

export interface AddSelfHostedRelayModalProps {
  open: boolean;
  onClose: () => void;
  t: (key: string, params?: Record<string, string | number>) => string;
  language?: string;
  onSubmit: (params: {
    name: string;
    wsUrl: string;
    accessToken: string;
    serverPubkeyHex: string;
    linkMode: RelayLinkMode;
  }) => Promise<void>;
  onShowToast?: (msg: string) => void;
}

/**
 * Dedicated modal opened by `+ 添加自建节点` in `SettingsCenterView`, combining
 * 1-click `kuku-relay` deployment commands with the client node configuration form.
 */
export function AddSelfHostedRelayModal(props: AddSelfHostedRelayModalProps) {
  const { open, onClose, t, language = "zh-CN", onSubmit, onShowToast } = props;

  const [nameInput, setNameInput] = useState("");
  const [urlInput, setUrlInput] = useState("");
  const [keyInput, setKeyInput] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [pubkeyInput, setPubkeyInput] = useState("");
  const [linkModeInput, setLinkModeInput] = useState<RelayLinkMode>("auto");
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !submitting) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose, submitting]);

  if (!open) return null;

  const handleSave = async () => {
    const trimmedUrl = urlInput.trim();
    if (!trimmedUrl || submitting) return;
    setSubmitting(true);
    try {
      await onSubmit({
        name: nameInput.trim(),
        wsUrl: trimmedUrl,
        accessToken: keyInput.trim(),
        serverPubkeyHex: pubkeyInput.trim(),
        linkMode: linkModeInput,
      });
      setNameInput("");
      setUrlInput("");
      setKeyInput("");
      setPubkeyInput("");
      setLinkModeInput("auto");
      setShowKey(false);
      onClose();
    } catch (err) {
      onShowToast?.(String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const modalNode = (
    <div
      className="kr-modal-backdrop"
      onClick={() => {
        if (!submitting) onClose();
      }}
    >
      <div
        className="kr-card"
        style={{
          width: "100%",
          maxWidth: 520,
          maxHeight: "90vh",
          overflowY: "auto",
          padding: 18,
          display: "flex",
          flexDirection: "column",
          gap: 12,
        }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 8,
          }}
        >
          <div style={{ fontSize: 15.5, fontWeight: 700 }}>{t("relayDeploy.modalTitle")}</div>
          <button
            type="button"
            className="kr-btn"
            disabled={submitting}
            onClick={onClose}
          >
            {t("app.cancel")}
          </button>
        </div>

        {/* Step 1: One-Click Server Deployment Command */}
        <SelfHostedRelayQuickDeployCard
          t={t}
          language={language}
          syncedAccessKey={keyInput}
          onSyncAccessKey={(nextKey) => {
            setKeyInput(nextKey);
            setShowKey(true);
          }}
          onShowToast={onShowToast}
        />

        {/* Step 2: Add Deployed Node to Client */}
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 4,
            borderTop: "1px solid var(--border-subtle)",
          }}
        >
          <div style={{ fontSize: 13, fontWeight: 700, color: "var(--text-strong)" }}>
            {t("relayDeploy.addFormTitle")}
          </div>

          <input
            className="kr-input"
            value={nameInput}
            onChange={(e) => setNameInput(e.target.value)}
            placeholder={t("hosts.selfHostedNamePlaceholder")}
          />

          <input
            className="kr-input"
            value={urlInput}
            onChange={(e) => {
              const nextVal = e.target.value;
              setUrlInput(nextVal);
              if (
                isWebControllerRuntime() &&
                nextVal.trim().toLowerCase().startsWith("https://") &&
                linkModeInput === "auto"
              ) {
                setLinkModeInput("https_stream");
              }
            }}
            placeholder={t("hosts.selfHostedUrlPlaceholder")}
          />

          {isWebControllerRuntime() && (
            <select
              className="kr-input"
              value={linkModeInput}
              onChange={(e) => setLinkModeInput(e.target.value as RelayLinkMode)}
            >
              <option value="auto">{t("hosts.relayLinkModeAuto")}</option>
              <option value="https_stream">{t("hosts.relayLinkModeHttpsStream")}</option>
              <option value="https_poll">{t("hosts.relayLinkModeHttpsPoll")}</option>
            </select>
          )}

          <div style={{ display: "flex", gap: 6 }}>
            <input
              className="kr-input"
              style={{ flex: 1 }}
              type={showKey ? "text" : "password"}
              value={keyInput}
              onChange={(e) => setKeyInput(e.target.value)}
              placeholder={t("relayDeploy.accessKeyPlaceholder")}
            />
            <button
              type="button"
              className="kr-btn"
              style={{ flexShrink: 0, padding: "0 10px", fontSize: 12 }}
              onClick={() => setShowKey((prev) => !prev)}
            >
              {showKey ? t("relayDeploy.hideKeyBtn") : t("relayDeploy.showKeyBtn")}
            </button>
          </div>

          <input
            className="kr-input"
            value={pubkeyInput}
            onChange={(e) => setPubkeyInput(e.target.value)}
            placeholder={t("hosts.selfHostedPubkeyPlaceholder")}
          />

          <div style={{ fontSize: 11, color: "var(--text-muted)", lineHeight: 1.45 }}>
            {t("hosts.selfHostedPrivacyHint")}
          </div>

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 2 }}>
            <button
              type="button"
              className="kr-btn"
              disabled={submitting}
              onClick={onClose}
            >
              {t("app.cancel")}
            </button>
            <button
              type="button"
              className="kr-btn primary"
              disabled={submitting || !urlInput.trim()}
              onClick={() => void handleSave()}
            >
              + {t("hosts.addSelfHostedBtn")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );

  if (typeof document !== "undefined" && document.body) {
    return createPortal(modalNode, document.body);
  }
  return modalNode;
}
