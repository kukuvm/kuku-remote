import { MixedMode, webview } from '@kit.ArkWeb';
import { common } from '@kit.AbilityKit';
import kukuCore from 'libkuku_remote_ohos.so';
import kukuOhosNdk from 'libkuku_ohos_ndk.so';
import {
  detectHarmonyDeviceType,
  HarmonyDeviceFormFactor,
  OhosShellBridge,
  SafeAreaInsetsVp,
} from '../common/OhosShellBridge';

interface NativeActionPayload {
  action?: string;
  text?: string;
  enabled?: boolean;
  kind?: string;
  light?: boolean;
  url?: string;
  step?: string;
  orientation?: string;
  immersive?: boolean;
  locked?: boolean;
  fixXPct?: number;
  fixYPct?: number;
}

interface QueuedHostEvent {
  eventName: string;
  payloadJson: string;
}

class KukuOhosJsProxy {
  private ctx: common.UIAbilityContext;
  private onHwSurfaceToggle: (active: boolean) => void;
  private cachedDeviceType: HarmonyDeviceFormFactor;

  constructor(ctx: common.UIAbilityContext, onHwSurfaceToggle: (active: boolean) => void) {
    this.ctx = ctx;
    this.onHwSurfaceToggle = onHwSurfaceToggle;
    this.cachedDeviceType = detectHarmonyDeviceType();
  }

  invoke(cmd: string, argsJson: string): Promise<string> {
    return kukuCore.invoke(cmd, argsJson);
  }

  startWindowDragging(): void {
    OhosShellBridge.shared().startWindowDragging();
  }

  closeWindow(): void {
    void this.ctx.terminateSelf();
  }

  setFullscreen(enabled: boolean): void {
    OhosShellBridge.shared().setFullscreen(Boolean(enabled));
  }

  copyText(text: string): Promise<boolean> {
    return OhosShellBridge.shared().copyTextToPasteboard(text ?? '');
  }

  readText(): Promise<string> {
    return OhosShellBridge.shared().readTextFromPasteboard();
  }

  vibrate(kindOrMs?: string | number): void {
    OhosShellBridge.shared().triggerVibration(kindOrMs);
  }

  setKeepScreenOn(enabled: boolean): void {
    OhosShellBridge.shared().setKeepScreenOn(Boolean(enabled));
  }

  getDeviceType(): string {
    return this.cachedDeviceType;
  }

  configureHwSurface(width: number, height: number, maxFps: number, isHevc: boolean): number {
    const rc = kukuOhosNdk.configureHwDecoder(width, height, maxFps, Boolean(isHevc));
    this.onHwSurfaceToggle(rc === 0);
    return rc;
  }

  feedHwAnnexB(
    annexB: Uint8Array,
    ptsUs: number,
    isKeyframe: boolean,
    isCodecConfig: boolean,
    isHevc: boolean
  ): number {
    return kukuOhosNdk.decodeAnnexBFrame(
      annexB,
      ptsUs,
      Boolean(isKeyframe),
      Boolean(isCodecConfig),
      Boolean(isHevc)
    );
  }

  stopHwSurface(): boolean {
    const ok = kukuOhosNdk.stopHwDecoder();
    this.onHwSurfaceToggle(false);
    return ok;
  }

  getHwSurfaceStats(): string {
    return kukuOhosNdk.getHwDecoderStats();
  }
}

@Entry
@Component
struct Index {
  private webController: webview.WebviewController = new webview.WebviewController();
  private xComponentController: XComponentController = new XComponentController();
  private abilityCtx: common.UIAbilityContext = getContext(this) as common.UIAbilityContext;
  private deviceType: HarmonyDeviceFormFactor = detectHarmonyDeviceType();
  private pageReady: boolean = false;
  private queuedEvents: Array<QueuedHostEvent> = [];
  @State private hwSurfaceActive: boolean = false;
  @StorageLink('pendingLaunchEpoch') @Watch('onPendingLaunchSignal') pendingLaunchEpoch: number = 0;

  private jsProxy: KukuOhosJsProxy = new KukuOhosJsProxy(this.abilityCtx, (active: boolean) => {
    this.hwSurfaceActive = active;
  });

  aboutToAppear(): void {
    kukuCore.onEvent((eventName: string, payloadJson: string) => {
      if (eventName === 'ohos-native-action') {
        this.handleNativeAction(payloadJson);
        return;
      }
      this.dispatchEventToArkWeb(eventName, payloadJson);
    });

    const bridge = OhosShellBridge.shared();
    bridge.setMetricsListener((insets: SafeAreaInsetsVp, windowMode: string) => {
      if (this.pageReady) {
        this.injectRuntimeGlobalsAndSafeArea(insets, windowMode);
      }
    });

    bridge.setLifecycleListener((foreground: boolean, screenShareActive: boolean) => {
      this.handleLifecycleChange(foreground, screenShareActive);
    });
  }

  aboutToDisappear(): void {
    kukuCore.onEvent(null);
    const bridge = OhosShellBridge.shared();
    bridge.setMetricsListener(null);
    bridge.setLifecycleListener(null);
    if (this.hwSurfaceActive) {
      kukuOhosNdk.stopHwDecoder();
      this.hwSurfaceActive = false;
    }
  }

  onPendingLaunchSignal(): void {
    if (!this.pageReady) {
      return;
    }
    this.flushPendingLaunchIntents();
  }

  private handleLifecycleChange(foreground: boolean, screenShareActive: boolean): void {
    const payloadJson = JSON.stringify({
      foreground,
      inBackground: !foreground,
      screenShareActive,
    });
    if (this.pageReady) {
      const script =
        `(function(){` +
        `if(window.__KUKU_OHOS__){window.__KUKU_OHOS__.inBackground=${!foreground};}` +
        `var root=document.documentElement;` +
        `if(root){root.dataset.ohosBackground=${JSON.stringify(foreground ? 'false' : 'true')};}` +
        `window.dispatchEvent(new CustomEvent("kuku:ohos-event",{detail:{event:"ohos-app-lifecycle",payload:${payloadJson}}}));` +
        `document.dispatchEvent(new CustomEvent("kuku:lifecycle",{detail:${payloadJson}}));` +
        `})();`;
      void this.webController.runJavaScript(script).catch(() => {});
    } else {
      this.dispatchEventToArkWeb('ohos-app-lifecycle', payloadJson);
    }
  }

  private flushPendingLaunchIntents(): void {
    const url = AppStorage.get<string>('pendingLaunchUrl') ?? '';
    if (url.length > 0) {
      AppStorage.setOrCreate<string>('pendingLaunchUrl', '');
      void kukuCore
        .invoke('parse_launch_deep_link', JSON.stringify({ url }))
        .then((parsedJson: string) => {
          this.dispatchEventToArkWeb('remote-launch-uri', parsedJson);
        })
        .catch(() => {});
    }

    const pkgPath = AppStorage.get<string>('pendingPackagePath') ?? '';
    if (pkgPath.length > 0) {
      AppStorage.setOrCreate<string>('pendingPackagePath', '');
      this.dispatchEventToArkWeb('remote-open-package', JSON.stringify({ path: pkgPath }));
    }
  }

  private handleNativeAction(payloadJson: string): void {
    let payload: NativeActionPayload = {};
    try {
      payload = JSON.parse(payloadJson) as NativeActionPayload;
    } catch (_) {
      return;
    }
    const bridge = OhosShellBridge.shared();
    switch (payload.action) {
      case 'clipboard_write':
        void bridge.copyTextToPasteboard(payload.text ?? '');
        break;
      case 'keep_screen_on':
        bridge.setKeepScreenOn(Boolean(payload.enabled));
        break;
      case 'vibrate':
        bridge.triggerVibration(payload.kind ?? 'light');
        break;
      case 'system_bar_theme':
        bridge.setSystemBarLight(Boolean(payload.light));
        break;
      case 'screen_orientation':
        bridge.setScreenOrientation(payload.orientation ?? 'auto');
        break;
      case 'immersive_bars':
        bridge.setFullscreen(Boolean(payload.immersive));
        break;
      case 'open_external_url':
        if (payload.url) {
          bridge.openExternalBrowser(this.abilityCtx, payload.url);
        }
        break;
      case 'open_system_settings':
        bridge.openAppSystemSettings(this.abilityCtx);
        break;
      case 'ensure_camera_permission':
        void bridge.ensureCameraPermission(this.abilityCtx);
        break;
      case 'start_screen_capture':
        void bridge.startScreenShareAssist(this.abilityCtx);
        break;
      case 'stop_screen_capture':
        void bridge.stopScreenShareAssist(this.abilityCtx);
        break;
      case 'request_permission':
        bridge.requestDesktopOrScreenPermission(this.abilityCtx, payload.kind ?? 'screen');
        break;
      case 'pointer_lock':
        this.dispatchEventToArkWeb('ohos-pointer-lock', payloadJson);
        break;
      default:
        break;
    }
  }

  private dispatchEventToArkWeb(eventName: string, payloadJson: string): void {
    const safePayload = payloadJson && payloadJson.trim().length > 0 ? payloadJson : 'null';
    if (!this.pageReady) {
      if (this.queuedEvents.length < 64) {
        this.queuedEvents.push({ eventName, payloadJson: safePayload });
      }
      return;
    }
    const script =
      `window.dispatchEvent(new CustomEvent("kuku:ohos-event",` +
      `{detail:{event:${JSON.stringify(eventName)},payload:${safePayload}}}));`;
    void this.webController.runJavaScript(script).catch(() => {});
  }

  private injectRuntimeGlobalsAndSafeArea(insets: SafeAreaInsetsVp, windowMode: string): void {
    const inBg = !OhosShellBridge.shared().isAppInForeground();
    const safeTop = Number.isFinite(insets.top) && insets.top > 0 ? insets.top : 0;
    const safeBottom = Number.isFinite(insets.bottom) && insets.bottom > 0 ? insets.bottom : 0;
    const safeLeft = Number.isFinite(insets.left) && insets.left > 0 ? insets.left : 0;
    const safeRight = Number.isFinite(insets.right) && insets.right > 0 ? insets.right : 0;
    const script =
      `(function(){` +
      `if(window.__KUKU_OHOS__){` +
      `window.__KUKU_OHOS__.deviceType=${JSON.stringify(this.deviceType)};` +
      `window.__KUKU_OHOS__.inBackground=${inBg};` +
      `}` +
      `window.__KUKU_SAFE_INSETS__={top:${safeTop},bottom:${safeBottom},left:${safeLeft},right:${safeRight}};` +
      `var root=document.documentElement;` +
      `if(root){` +
      `root.dataset.ohosDeviceType=${JSON.stringify(this.deviceType)};` +
      `root.dataset.ohosWindowMode=${JSON.stringify(windowMode)};` +
      `root.dataset.ohosBackground=${JSON.stringify(inBg ? 'true' : 'false')};` +
      `root.style.setProperty("--safe-top","${safeTop}px");` +
      `root.style.setProperty("--safe-bottom","${safeBottom}px");` +
      `root.style.setProperty("--safe-left","${safeLeft}px");` +
      `root.style.setProperty("--safe-right","${safeRight}px");` +
      `root.style.setProperty("--kuku-safe-top","${safeTop}px");` +
      `root.style.setProperty("--kuku-safe-bottom","${safeBottom}px");` +
      `root.style.setProperty("--kuku-safe-left","${safeLeft}px");` +
      `root.style.setProperty("--kuku-safe-right","${safeRight}px");` +
      `}` +
      `window.dispatchEvent(new CustomEvent("kuku:ohos-event",{detail:{event:"ohos-window-metrics",payload:{` +
      `deviceType:${JSON.stringify(this.deviceType)},` +
      `windowMode:${JSON.stringify(windowMode)},` +
      `safeTop:${safeTop},safeBottom:${safeBottom},safeLeft:${safeLeft},safeRight:${safeRight}` +
      `}}}));` +
      `})();`;
    void this.webController.runJavaScript(script).catch(() => {});
  }

  build() {
    Stack() {
      // H2 Zero-Copy Hardware Decoder Surface (`OH_VideoDecoder` -> `OHNativeWindow` up to 120Hz)
      XComponent({
        id: 'kuku_remote_hw_surface',
        type: XComponentType.SURFACE,
        libraryname: 'kuku_ohos_ndk',
        controller: this.xComponentController,
      })
        .width('100%')
        .height('100%')
        .visibility(this.hwSurfaceActive ? Visibility.Visible : Visibility.Hidden)

      Web({
        src: $rawfile('index.html'),
        controller: this.webController,
      })
        .javaScriptAccess(true)
        .domStorageAccess(true)
        .fileAccess(true)
        .imageAccess(true)
        .onlineImageAccess(true)
        .mixedMode(MixedMode.All)
        .mediaPlayGestureAccess(false)
        .zoomAccess(false)
        .horizontalScrollBarAccess(false)
        .verticalScrollBarAccess(false)
        .focusable(true)
        .defaultFocus(true)
        .onContextMenuShow(() => false)
        .backgroundColor(this.hwSurfaceActive ? '#00000000' : '#0B0F19')
        .javaScriptProxy({
          object: this.jsProxy,
          name: '__KUKU_OHOS__',
          methodList: [
            'invoke',
            'startWindowDragging',
            'closeWindow',
            'setFullscreen',
            'copyText',
            'readText',
            'vibrate',
            'setKeepScreenOn',
            'getDeviceType',
            'configureHwSurface',
            'feedHwAnnexB',
            'stopHwSurface',
            'getHwSurfaceStats',
          ],
          asyncMethodList: ['invoke', 'copyText', 'readText'],
          controller: this.webController,
        })
        .onPageBegin(() => {
          const bridge = OhosShellBridge.shared();
          this.injectRuntimeGlobalsAndSafeArea(
            bridge.getSafeAreaInsetsVp(),
            bridge.getWindowModeTag()
          );
        })
        .onPageEnd(() => {
          this.pageReady = true;
          const bridge = OhosShellBridge.shared();
          this.injectRuntimeGlobalsAndSafeArea(
            bridge.getSafeAreaInsetsVp(),
            bridge.getWindowModeTag()
          );
          if (this.queuedEvents.length > 0) {
            const batch = this.queuedEvents.slice();
            this.queuedEvents = [];
            for (let i = 0; i < batch.length; i++) {
              const item = batch[i];
              this.dispatchEventToArkWeb(item.eventName, item.payloadJson);
            }
          }
          this.flushPendingLaunchIntents();
        })
        .width('100%')
        .height('100%')
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0B0F19')
  }
}
