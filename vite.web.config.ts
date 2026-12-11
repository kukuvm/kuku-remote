import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const HERE_DIR = path.dirname(fileURLToPath(import.meta.url));
const VERSION_PATH = [
  path.join(HERE_DIR, "VERSION"),
  path.join(path.resolve(HERE_DIR, ".."), "VERSION"),
].find((cand) => fs.existsSync(cand));
const VERSION_RAW = VERSION_PATH
  ? fs.readFileSync(VERSION_PATH, "utf8").trim()
  : "0.1.8.0057";

function kukuWebRemotePlugin(): Plugin {
  return {
    name: "kuku-web-remote-meta",
    transformIndexHtml(html) {
      return html
        .replace(
          "<title>KuKu Remote</title>",
          `<title>KuKu 远程网页版 — 免安装端到端加密远控工作台</title>\n` +
            `    <meta name="description" content="KuKu 远程网页版纯主控端（web-remote.kukuvm.com）：登录状态与设置 100% 存储在浏览器本地，全链路 X25519 + ChaCha20-Poly1305 端到端加密，支持 60-144FPS WebCodecs 硬解画面、零 SSH 远程终端与文件传输。" />\n` +
            `    <meta name="theme-color" content="#0b0f17" />\n` +
            `    <link rel="manifest" href="/manifest.webmanifest" />`
        )
        .replace('src="/src/boot.ts"', 'src="/src/main.tsx"');
    },
    generateBundle() {
      this.emitFile({
        type: "asset",
        fileName: "version.json",
        source: JSON.stringify(
          {
            product: "kuku-remote-web-controller",
            domain: "web-remote.kukuvm.com",
            version: VERSION_RAW,
            built_at: new Date().toISOString(),
            local_state_only: true,
            supports_agent_target: false,
          },
          null,
          2
        ),
      });
    },
  };
}

export default defineConfig({
  base: "/",
  define: {
    __KUKU_WEB_BUILD_VERSION__: JSON.stringify(VERSION_RAW),
  },
  plugins: [react(), kukuWebRemotePlugin()],
  clearScreen: false,
  worker: {
    format: "es",
  },
  build: {
    outDir: "dist-web",
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes("node_modules/react-dom") || id.includes("node_modules/react/")) {
            return "vendor-react";
          }
          if (id.includes("/src/i18n/")) {
            return "i18n-catalog";
          }
          if (id.includes("/src/web-runtime/")) {
            return "web-runtime";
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
});
