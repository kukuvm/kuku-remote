import React, { useEffect } from "react";
import type {
  DisplayResolutionRequestSpec,
  DisplayResolutionScope,
  SavedDisplayResolutionPolicy,
} from "../utils/displayResolutionPolicy";

export interface DisplayResolutionScopeModalProps {
  t: (key: string, params?: Record<string, string | number>) => string;
  open: boolean;
  spec: DisplayResolutionRequestSpec | null;
  currentSavedPolicy: SavedDisplayResolutionPolicy | null;
  busy?: boolean;
  onSelectScope: (scope: DisplayResolutionScope) => void;
  onCancel: () => void;
}

export function DisplayResolutionScopeModal(
  props: DisplayResolutionScopeModalProps
): React.ReactElement | null {
  const { t, open, spec, currentSavedPolicy, busy = false, onSelectScope, onCancel } = props;

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        ev.stopPropagation();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [open, busy, onCancel]);

  if (!open || !spec) return null;

  const targetSummary =
    spec.displayLabel ||
    (spec.kind === "fit_window"
      ? t("stage.proHostDisplayResFitWindow")
      : spec.kind === "restore"
      ? t("stage.resScopeRestoreTarget")
      : `${spec.width}×${spec.height}${spec.hiDpi ? " (HiDPI)" : ""}`);

  const isRestore = spec.kind === "restore";

  const options: Array<{
    scope: DisplayResolutionScope;
    title: string;
    badge: string;
    desc: string;
    isCurrent: boolean;
  }> = [
    {
      scope: "temporary",
      title: t("stage.resScopeTempTitle"),
      badge: t("stage.resScopeTempBadge"),
      desc: isRestore ? t("stage.resScopeRestoreTempDesc") : t("stage.resScopeTempDesc"),
      isCurrent: false,
    },
    {
      scope: "on_connect",
      title: isRestore ? t("stage.resScopeClearAutoTitle") : t("stage.resScopeOnConnectTitle"),
      badge: t("stage.resScopeOnConnectBadge"),
      desc: isRestore ? t("stage.resScopeRestoreClearDesc") : t("stage.resScopeOnConnectDesc"),
      isCurrent: !isRestore && currentSavedPolicy?.scope === "on_connect",
    },
    {
      scope: "permanent",
      title: t("stage.resScopePermanentTitle"),
      badge: t("stage.resScopePermanentBadge"),
      desc: isRestore ? t("stage.resScopeRestorePermDesc") : t("stage.resScopePermanentDesc"),
      isCurrent: !isRestore && currentSavedPolicy?.scope === "permanent",
    },
  ];

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label={t("stage.resScopeModalTitle")}
      onPointerDown={(e) => {
        e.stopPropagation();
        if (e.target === e.currentTarget && !busy) {
          onCancel();
        }
      }}
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 10060,
        background: "rgba(9, 13, 22, 0.62)",
        backdropFilter: "blur(6px)",
        WebkitBackdropFilter: "blur(6px)",
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: "max(16px, env(safe-area-inset-top)) 16px max(16px, env(safe-area-inset-bottom))",
      }}
    >
      <div
        style={{
          width: "100%",
          maxWidth: 420,
          borderRadius: 16,
          background: "var(--bg-surface, #161f2e)",
          border: "1px solid var(--border-subtle, rgba(148, 163, 184, 0.22))",
          boxShadow: "0 22px 54px rgba(0, 0, 0, 0.44)",
          color: "var(--text-primary, #f8fafc)",
          padding: "18px 18px 16px",
          display: "flex",
          flexDirection: "column",
          gap: 12,
        }}
      >
        <div style={{ display: "flex", alignItems: "flex-start", justifyContent: "space-between", gap: 10 }}>
          <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
            <div style={{ fontSize: 15, fontWeight: 700, lineHeight: 1.3 }}>
              {t("stage.resScopeModalTitle")}
            </div>
            <div style={{ fontSize: 12.5, color: "var(--text-secondary, #94a3b8)", lineHeight: 1.4 }}>
              {t("stage.resScopeModalTarget", { res: targetSummary })}
            </div>
          </div>
          <button
            type="button"
            aria-label={t("common.cancel")}
            disabled={busy}
            onClick={onCancel}
            style={{
              width: 28,
              height: 28,
              minHeight: 28,
              borderRadius: 8,
              border: "1px solid var(--border-subtle, rgba(148, 163, 184, 0.2))",
              background: "var(--bg-elevated, rgba(255,255,255,0.05))",
              color: "var(--text-secondary, #94a3b8)",
              cursor: busy ? "not-allowed" : "pointer",
              display: "inline-flex",
              alignItems: "center",
              justifyContent: "center",
              fontSize: 15,
              flexShrink: 0,
            }}
          >
            ✕
          </button>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          {options.map((opt) => (
            <button
              key={opt.scope}
              type="button"
              data-testid={`res-scope-${opt.scope}`}
              disabled={busy}
              onClick={() => onSelectScope(opt.scope)}
              style={{
                width: "100%",
                textAlign: "left",
                padding: "11px 13px",
                borderRadius: 12,
                border: opt.isCurrent
                  ? "1.5px solid var(--accent, #3b82f6)"
                  : "1px solid var(--border-subtle, rgba(148, 163, 184, 0.22))",
                background: opt.isCurrent
                  ? "rgba(59, 130, 246, 0.12)"
                  : "var(--bg-elevated, rgba(148, 163, 184, 0.07))",
                color: "var(--text-primary, #f8fafc)",
                cursor: busy ? "wait" : "pointer",
                display: "flex",
                flexDirection: "column",
                gap: 4,
                transition: "border-color 0.15s ease, background 0.15s ease",
              }}
            >
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <span style={{ fontSize: 13.5, fontWeight: 650 }}>{opt.title}</span>
                <span
                  style={{
                    fontSize: 11,
                    fontWeight: 600,
                    padding: "2px 7px",
                    borderRadius: 999,
                    background: opt.isCurrent
                      ? "var(--accent, #3b82f6)"
                      : "rgba(148, 163, 184, 0.16)",
                    color: opt.isCurrent ? "#ffffff" : "var(--text-secondary, #cbd5e1)",
                  }}
                >
                  {opt.isCurrent ? t("stage.resScopeActiveTag") : opt.badge}
                </span>
              </div>
              <div
                style={{
                  fontSize: 12,
                  color: "var(--text-secondary, #94a3b8)",
                  lineHeight: 1.42,
                }}
              >
                {opt.desc}
              </div>
            </button>
          ))}
        </div>

        <div style={{ display: "flex", justifyContent: "flex-end", paddingTop: 2 }}>
          <button
            type="button"
            className="kr-btn"
            disabled={busy}
            onClick={onCancel}
            style={{ height: 32, minHeight: 32, padding: "0 14px", fontSize: 12.5 }}
          >
            {t("common.cancel")}
          </button>
        </div>
      </div>
    </div>
  );
}
