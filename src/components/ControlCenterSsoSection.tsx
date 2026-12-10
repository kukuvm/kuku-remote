import { useEffect, useState } from "react";
import { remoteApi } from "../api/remote";
import type {
  AccountSessionView,
  AppSsoChallengeView,
  PublicOAuthProviderBrief,
} from "../types/remote";

interface ControlCenterSsoSectionProps {
  t: (key: string, vars?: Record<string, string | number>) => string;
  cloudUrl?: string | null;
  showDivider?: boolean;
  onShowToast: (msg: string) => void;
  onSuccess: (session: AccountSessionView, trustMode: string) => void;
}

export function ControlCenterSsoSection({
  t,
  cloudUrl,
  showDivider = true,
  onShowToast,
  onSuccess,
}: ControlCenterSsoSectionProps) {
  const [providers, setProviders] = useState<PublicOAuthProviderBrief[]>([]);
  const [challenge, setChallenge] = useState<AppSsoChallengeView | null>(null);
  const [startingCode, setStartingCode] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void remoteApi
      .listControlOAuthProviders(cloudUrl)
      .then((list) => {
        if (!cancelled) {
          setProviders(Array.isArray(list) ? list : []);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      void remoteApi.cancelControlAppSsoLogin().catch(() => {});
    };
  }, [cloudUrl]);

  useEffect(() => {
    if (!challenge || challenge.status !== "pending") return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      void remoteApi
        .pollControlAppSsoLogin(challenge.ticket_id)
        .then((res) => {
          if (cancelled) return;
          if (res.status === "approved" && res.session) {
            setChallenge(null);
            onSuccess(res.session, res.trust_mode);
          } else if (res.status === "expired" || res.status === "cancelled") {
            setChallenge(res);
          }
        })
        .catch(() => {});
    }, 1200);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [challenge, onSuccess]);

  const handleStart = (providerHint?: string, authScope?: string) => {
    const tag = authScope ? `${authScope}:${providerHint || "__control__"}` : (providerHint || "__control__");
    setStartingCode(tag);
    void remoteApi
      .startControlAppSsoLogin(providerHint ?? null, cloudUrl, authScope ?? null)
      .then((res) => {
        setChallenge(res);
        if (res.oauth_providers && res.oauth_providers.length > 0 && !authScope) {
          setProviders(res.oauth_providers);
        }
      })
      .catch((err) => {
        onShowToast(String(err));
      })
      .finally(() => {
        setStartingCode(null);
      });
  };

  if (challenge && challenge.status === "pending") {
    return (
      <div
        style={{
          padding: "12px",
          borderRadius: 10,
          background: "var(--bg-elevated)",
          border: "1px solid var(--accent-border, var(--border-subtle))",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        <div style={{ fontSize: 11.5, color: "var(--text-secondary)", textAlign: "center" }}>
          {t("app.ssoPairCodeHint")}
        </div>
        <div
          style={{
            fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
            fontSize: 22,
            fontWeight: 800,
            letterSpacing: "0.14em",
            textAlign: "center",
            color: "var(--text-primary)",
            padding: "4px 0",
          }}
        >
          {challenge.verification_code}
        </div>
        <div style={{ fontSize: 11.5, color: "var(--text-muted)", textAlign: "center", lineHeight: 1.5 }}>
          {t("app.ssoWaitingBrowserDesc")}
        </div>
        <div style={{ display: "flex", gap: 6, marginTop: 2 }}>
          <button
            type="button"
            className="kr-btn primary"
            style={{ flex: 1, fontSize: 12 }}
            onClick={() => {
              void remoteApi.openExternalUrl(challenge.authorize_url).catch((e) => onShowToast(String(e)));
            }}
          >
            {t("app.ssoReopenBrowserBtn")}
          </button>
          <button
            type="button"
            className="kr-btn"
            style={{ fontSize: 12 }}
            onClick={() => {
              void navigator.clipboard
                ?.writeText(challenge.authorize_url)
                .then(() => onShowToast(t("app.ssoLinkCopiedToast")))
                .catch(() => {});
            }}
          >
            {t("app.ssoCopyLinkBtn")}
          </button>
          <button
            type="button"
            className="kr-btn"
            style={{ fontSize: 12 }}
            onClick={() => {
              setChallenge(null);
              void remoteApi.cancelControlAppSsoLogin().catch(() => {});
            }}
          >
            {t("app.cancel")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <button
        type="button"
        className="kr-btn primary"
        style={{ width: "100%", justifyContent: "center", fontWeight: 700, minHeight: 36 }}
        disabled={startingCode !== null}
        onClick={() => handleStart(undefined)}
      >
        {startingCode === "__control__"
          ? t("app.ssoOpeningBrowser")
          : t("app.ssoControlCenterBtn")}
      </button>

      <button
        type="button"
        className="kr-btn"
        style={{ width: "100%", justifyContent: "center", fontWeight: 600, minHeight: 33, fontSize: 12 }}
        disabled={startingCode !== null}
        onClick={() => handleStart(undefined, "kukuvm")}
      >
        {startingCode === "kukuvm:__control__"
          ? t("app.ssoOpeningBrowser")
          : t("app.ssoVmControlCenterBtn")}
      </button>

      {providers.length > 0 && (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(112px, 1fr))",
            gap: 6,
          }}
        >
          {providers.map((p) => (
            <button
              key={p.provider_code}
              type="button"
              className="kr-btn"
              style={{
                justifyContent: "center",
                gap: 6,
                fontSize: 12,
                minHeight: 32,
              }}
              disabled={startingCode !== null}
              onClick={() => handleStart(p.provider_code)}
            >
              {p.icon_url ? (
                <img
                  src={p.icon_url}
                  alt=""
                  style={{ width: 14, height: 14, borderRadius: 3, objectFit: "contain" }}
                />
              ) : null}
              <span>{p.display_name}</span>
            </button>
          ))}
        </div>
      )}

      {showDivider && (
        <div
          style={{
            display: "flex",
            alignItems: "center",
            gap: 8,
            margin: "2px 0",
            fontSize: 11,
            color: "var(--text-muted)",
          }}
        >
          <span style={{ flex: 1, height: 1, background: "var(--border-subtle)" }} />
          <span>{t("app.ssoOrEmailDivider")}</span>
          <span style={{ flex: 1, height: 1, background: "var(--border-subtle)" }} />
        </div>
      )}
    </div>
  );
}
