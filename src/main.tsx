import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { I18nProvider } from "./i18n";
import { installGlobalFrontendDiagHooks } from "./utils/diagLogger";
import "./styles.css";

installGlobalFrontendDiagHooks();

if (typeof window !== "undefined" && window.location.search.includes("view=host-guard")) {
  document.documentElement.dataset.guardView = "1";
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ErrorBoundary>
      <I18nProvider>
        <App />
      </I18nProvider>
    </ErrorBoundary>
  </React.StrictMode>
);
