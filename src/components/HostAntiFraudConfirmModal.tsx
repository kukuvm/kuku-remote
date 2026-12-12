import { createPortal } from "react-dom";

interface HostAntiFraudConfirmModalProps {
  open: boolean;
  t: (key: string, vars?: Record<string, string | number>) => string;
  onCancel: () => void;
  onConfirm: () => void;
}

/**
 * Mandatory red anti-fraud confirmation dialog displayed before enabling local remote-controlled
 * hosting (`resume_agent_hosting`) from any UI entry point or desktop system tray.
 */
export function HostAntiFraudConfirmModal({
  open,
  t,
  onCancel,
  onConfirm,
}: HostAntiFraudConfirmModalProps) {
  if (!open || typeof document === "undefined") {
    return null;
  }

  return createPortal(
    <div
      className="kr-modal-backdrop"
      style={{ zIndex: 94 }}
      onClick={(e) => e.stopPropagation()}
    >
      <div
        className="kr-modal"
        role="alertdialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
        style={{
          width: "min(410px, 100%)",
          border: "2px solid rgba(239, 68, 68, 0.72)",
          boxShadow: "0 18px 48px rgba(220, 38, 38, 0.24), var(--shadow-lg)",
          display: "flex",
          flexDirection: "column",
          gap: 14,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            fontSize: 16,
            fontWeight: 800,
            color: "var(--danger-text, #dc2626)",
          }}
        >
          <span aria-hidden="true">⚠️</span>
          <span>{t("agentShield.antiFraudTitle")}</span>
        </div>

        <div
          style={{
            padding: "12px 14px",
            borderRadius: 10,
            background: "rgba(239, 68, 68, 0.16)",
            border: "1.5px solid rgba(239, 68, 68, 0.58)",
            color: "var(--danger-text, #dc2626)",
            fontSize: 13.5,
            fontWeight: 800,
            lineHeight: 1.6,
          }}
        >
          {t("agentShield.antiFraudPrompt")}
        </div>

        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 2 }}>
          <button
            type="button"
            className="kr-btn"
            onClick={onCancel}
          >
            {t("app.cancel")}
          </button>
          <button
            type="button"
            className="kr-btn danger"
            style={{ fontWeight: 700 }}
            onClick={onConfirm}
          >
            {t("agentShield.antiFraudConfirmBtn")}
          </button>
        </div>
      </div>
    </div>,
    document.body
  );
}
