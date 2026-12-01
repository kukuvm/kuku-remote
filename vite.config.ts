import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;

export default defineConfig(async () => ({
  plugins: [react()],
  clearScreen: false,
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules/react-dom") || id.includes("node_modules/react/")) {
            return "vendor-react";
          }
          if (id.includes("node_modules/@tauri-apps/")) {
            return "vendor-tauri";
          }
          if (id.includes("/src/i18n/")) {
            return "i18n-catalog";
          }
          if (
            id.includes("/src/components/SettingsCenterView") ||
            id.includes("/src/components/AboutAndFeedbackModal") ||
            id.includes("/src/components/CrashReportDialog")
          ) {
            return "remote-modals";
          }
          if (id.includes("/src/utils/")) {
            return "remote-utils";
          }
        },
      },
    },
  },
  server: {
    port: 1422,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1423,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
