import React from "react";
import { reportHotUiBootFailure } from "../api/remote";
import enMessages from "../i18n/locales/en-US.json";
import zhMessages from "../i18n/locales/zh-CN.json";

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

export class ErrorBoundary extends React.Component<
  { children: React.ReactNode },
  ErrorBoundaryState
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { hasError: false, message: "" };
  }

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return {
      hasError: true,
      message: error?.message || String(error) || "Unexpected error",
    };
  }

  override componentDidCatch(error: Error): void {
    if (
      typeof window !== "undefined" &&
      window.__KUKU_ACTIVE_HOT_UI_VERSION__ &&
      !window.__KUKU_HOT_UI_CONFIRMED__
    ) {
      window.__KUKU_HOT_UI_FATAL__ = true;
      window.__KUKU_CLEAR_HOT_UI_WATCHDOG__?.();
      void reportHotUiBootFailure(
        window.__KUKU_ACTIVE_HOT_UI_VERSION__,
        error?.message || String(error) || "render_crash"
      ).finally(() => {
        window.location.reload();
      });
    }
  }

  override render() {
    if (this.state.hasError) {
      const lang =
        (typeof window !== "undefined" &&
          (window.localStorage.getItem("kuku_remote_lang") || navigator.language)) ||
        "en";
      const isZh = lang.toLowerCase().startsWith("zh");
      const dict = isZh ? zhMessages : enMessages;
      return (
        <div
          style={{
            minHeight: "100%",
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            padding: 24,
            background: "var(--bg-canvas, #09090b)",
            color: "var(--text-primary, #f4f4f5)",
            gap: 12,
            textAlign: "center",
          }}
        >
          <h2 style={{ margin: 0, fontSize: 17 }}>{dict.app.errorTitle}</h2>
          <p style={{ margin: 0, fontSize: 12.5, opacity: 0.78, maxWidth: 420 }}>
            {this.state.message}
          </p>
          <button
            type="button"
            className="kr-btn primary"
            onClick={() => window.location.reload()}
          >
            {dict.app.errorReloadBtn}
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
