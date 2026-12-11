import { useEffect, useRef, useState } from "react";
import { listenHostEvent, remoteApi } from "../api/remote";
import type {
  AccountSessionView,
  AppSsoChallengeView,
  PublicOAuthProviderBrief,
} from "../types/remote";
import { OAuthProviderIcon } from "./OAuthProviderIcon";

interface ControlCenterSsoSectionProps {
  t: (key: string, vars?: Record<string, string | number>) => string;
  cloudUrl?: string | null;
  showDivider?: boolean;
  onShowToast: (msg: string) => void;
  onSuccess: (session: AccountSessionView, trustMode: string, ticketId?: string) => void;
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

  const onSuccessRef = useRef(onSuccess);
  onSuccessRef.current = onSuccess;
  const pollInFlightRef = useRef(false);
  const completedTicketRef = useRef<string>("");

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
    };
  }, [cloudUrl]);

  useEffect(() => {
    return () => {
      if (!completedTicketRef.current) {
        void remoteApi.cancelControlAppSsoLogin().catch(() => {});
      }
    };
  }, []);

  const ticketId = challenge?.ticket_id ?? "";
  const ticketStatus = challenge?.status ?? "";

  useEffect(() => {
    if (!ticketId || ticketStatus !== "pending") return;
    let cancelled = false;
    pollInFlightRef.current = false;

    const finishApproved = (res: AppSsoChallengeView) => {
      if (!res.session || completedTicketRef.current === res.ticket_id) return;
      completedTicketRef.current = res.ticket_id;
      setChallenge(null);
      onSuccessRef.current(res.session, res.trust_mode, res.ticket_id);
    };

    const pollNow = () => {
      if (cancelled || pollInFlightRef.current || completedTicketRef.current === ticketId) {
        return;
      }
      pollInFlightRef.current = true;
      void remoteApi
        .pollControlAppSsoLogin(ticketId)
        .then((res) => {
          if (cancelled) return;
          if (res.status === "approved" && res.session) {
            finishApproved(res);
          } else if (res.status === "expired" || res.status === "cancelled") {
            setChallenge(res);
          }
        })
        .catch(() => {})
        .finally(() => {
          pollInFlightRef.current = false;
        });
    };

    const onVisibilityChange = () => {
      if (typeof document === "undefined" || document.visibilityState === "visible") {
        pollNow();
      }
    };

    const timer = window.setInterval(pollNow, 1100);
    window.addEventListener("focus", pollNow);
    window.addEventListener("pageshow", pollNow);
    document.addEventListener("visibilitychange", onVisibilityChange);

    let unlistenWakeup: (() => void) | undefined;
    let unlistenApproved: (() => void) | undefined;
    void listenHostEvent("app-sso-wakeup", () => {
      pollNow();
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenWakeup = fn;
      })
      .catch(() => {});
    void listenHostEvent<AppSsoChallengeView>("account-sso-approved", (ev) => {
      if (cancelled) return;
      const res = ev.payload;
      if (res && res.ticket_id === ticketId && res.status === "approved" && res.session) {
        finishApproved(res);
      }
    })
      .then((fn) => {
        if (cancelled) fn();
        else unlistenApproved = fn;
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      window.clearInterval(timer);
      window.removeEventListener("focus", pollNow);
      window.removeEventListener("pageshow", pollNow);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      unlistenWakeup?.();
      unlistenApproved?.();
    };
  }, [ticketId, ticketStatus]);

  const handleStart = (providerHint?: string, authScope?: string) => {
    const tag = authScope
      ? `${authScope}:${providerHint || "__control__"}`
      : providerHint || "__control__";
    completedTicketRef.current = "";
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
              void remoteApi
                .openExternalUrl(challenge.authorize_url)
                .catch((e) => onShowToast(String(e)));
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
        style={{
          width: "100%",
          justifyContent: "center",
          fontWeight: 600,
          minHeight: 33,
          fontSize: 12,
        }}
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
              <OAuthProviderIcon
                providerCode={p.provider_code}
                displayName={p.display_name}
                iconUrl={p.icon_url}
                size={15}
              />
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
