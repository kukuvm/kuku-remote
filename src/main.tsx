import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { confirmHotUiHealthy } from "./api/remote";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { I18nProvider } from "./i18n";
import { initThemeOnBoot } from "./theme/themeEngine";
import { installGlobalFrontendDiagHooks } from "./utils/diagLogger";
import "./styles.css";

installGlobalFrontendDiagHooks();
initThemeOnBoot();

if (typeof window !== "undefined" && window.location.search.includes("view=host-guard")) {
  document.documentElement.dataset.guardView = "1";
}

const rootEl = document.getElementById("root") as HTMLElement;
ReactDOM.createRoot(rootEl).render(
  <React.StrictMode>
    <ErrorBoundary>
      <I18nProvider>
        <App />
      </I18nProvider>
    </ErrorBoundary>
  </React.StrictMode>
);

if (typeof window !== "undefined" && window.__KUKU_ACTIVE_HOT_UI_VERSION__) {
  const hotVer = window.__KUKU_ACTIVE_HOT_UI_VERSION__;
  window.requestAnimationFrame(() => {
    window.setTimeout(() => {
      if (!window.__KUKU_HOT_UI_FATAL__ && rootEl && rootEl.childElementCount > 0) {
        window.__KUKU_HOT_UI_CONFIRMED__ = true;
        window.__KUKU_CLEAR_HOT_UI_WATCHDOG__?.();
        void confirmHotUiHealthy(hotVer).catch(() => {});
      }
    }, 150);
  });
}
