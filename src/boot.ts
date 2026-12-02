import {
  getHotUiBootDescriptor,
  reportHotUiBootFailure,
} from "./api/remote";

declare global {
  interface Window {
    __KUKU_ACTIVE_HOT_UI_VERSION__?: string;
    __KUKU_HOT_UI_CONFIRMED__?: boolean;
    __KUKU_HOT_UI_FATAL__?: boolean;
    __KUKU_CLEAR_HOT_UI_WATCHDOG__?: () => void;
  }
}

async function bootstrapKuKuRemote(): Promise<void> {
  if (import.meta.env.DEV) {
    await import("./main");
    return;
  }

  try {
    const desc = await getHotUiBootDescriptor();
    if (desc.active && desc.baseUrl && desc.entryJs) {
      const base = desc.baseUrl.replace(/\/$/, "");
      window.__KUKU_ACTIVE_HOT_UI_VERSION__ = desc.version;
      window.__KUKU_HOT_UI_CONFIRMED__ = false;

      for (const cssRel of desc.cssFiles || []) {
        const href = `${base}/${cssRel.replace(/^\//, "")}`;
        const link = document.createElement("link");
        link.rel = "stylesheet";
        link.crossOrigin = "anonymous";
        link.href = href;
        link.dataset.kukuHotUi = desc.version;
        document.head.appendChild(link);
      }

      const watchdog = window.setTimeout(() => {
        if (!window.__KUKU_HOT_UI_CONFIRMED__) {
          void reportHotUiBootFailure(desc.version, "watchdog_8s_timeout").finally(() => {
            window.location.reload();
          });
        }
      }, 8000);
      window.__KUKU_CLEAR_HOT_UI_WATCHDOG__ = () => window.clearTimeout(watchdog);

      try {
        const entryUrl = `${base}/${desc.entryJs.replace(/^\//, "")}`;
        await import(/* @vite-ignore */ entryUrl);
        return;
      } catch (hotErr) {
        window.clearTimeout(watchdog);
        document
          .querySelectorAll("link[data-kuku-hot-ui]")
          .forEach((el) => el.parentNode?.removeChild(el));
        window.__KUKU_ACTIVE_HOT_UI_VERSION__ = undefined;
        await reportHotUiBootFailure(desc.version, String(hotErr));
      }
    }
  } catch {
    // Non-Tauri browser preview or unavailable IPC — load built-in bundle directly
  }

  await import("./main");
}

void bootstrapKuKuRemote();
