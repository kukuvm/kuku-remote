import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;

function kukuUiEntryManifestPlugin(): Plugin {
  return {
    name: "kuku-ui-entry-manifest",
    generateBundle(_options, bundle) {
      let entryJs = "";
      const cssSet = new Set<string>();
      for (const [fileName, item] of Object.entries(bundle)) {
        if (item.type === "chunk") {
          const facade = (item.facadeModuleId || "").replace(/\\/g, "/");
          if (facade.endsWith("/src/main.tsx")) {
            entryJs = fileName;
          }
        } else if (item.type === "asset" && fileName.endsWith(".css")) {
          cssSet.add(fileName);
        }
      }
      if (!entryJs) {
        for (const [fileName, item] of Object.entries(bundle)) {
          if (item.type === "chunk" && item.isEntry) {
            entryJs = fileName;
            break;
          }
        }
      }
      this.emitFile({
        type: "asset",
        fileName: "kuku-ui-entry.json",
        source: JSON.stringify(
          {
            entryJs,
            cssFiles: Array.from(cssSet),
          },
          null,
          2
        ),
      });
    },
  };
}

export default defineConfig(async () => ({
  base: "./",
  plugins: [react(), kukuUiEntryManifestPlugin()],
  clearScreen: false,
  build: {
    target: ["es2020", "safari14", "chrome87"],
    cssTarget: ["safari14", "chrome87"],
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
          if (
            id.includes("/src/components/ScreenWallGridView") ||
            id.includes("/src/components/RemoteTerminalView") ||
            id.includes("/src/components/TransferToolsView")
          ) {
            return "remote-workspace";
          }
          if (
            id.includes("/src/components/MobileControlCenter") ||
            id.includes("/src/components/MobileKeyboardDock") ||
            id.includes("/src/components/MobileGestureGuide") ||
            id.includes("/src/components/TouchVirtualMouseOverlay")
          ) {
            return "remote-mobile-hud";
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
