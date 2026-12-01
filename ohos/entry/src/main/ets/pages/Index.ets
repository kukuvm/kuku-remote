import { webview } from '@kit.ArkWeb';
import { common } from '@kit.AbilityKit';
import kukuCore from 'libkuku_remote_ohos.so';

class KukuOhosJsProxy {
  private ctx: common.UIAbilityContext;

  constructor(ctx: common.UIAbilityContext) {
    this.ctx = ctx;
  }

  invoke(cmd: string, argsJson: string): Promise<string> {
    return kukuCore.invoke(cmd, argsJson);
  }

  closeWindow(): void {
    void this.ctx.terminateSelf();
  }
}

@Entry
@Component
struct Index {
  private webController: webview.WebviewController = new webview.WebviewController();
  private xComponentController: XComponentController = new XComponentController();
  private jsProxy: KukuOhosJsProxy = new KukuOhosJsProxy(getContext(this) as common.UIAbilityContext);
  @StorageLink('pendingLaunchUrl') @Watch('onPendingLaunchUrl') pendingLaunchUrl: string = '';

  onPendingLaunchUrl(): void {
    if (!this.pendingLaunchUrl) {
      return;
    }
    const url = this.pendingLaunchUrl;
    AppStorage.setOrCreate<string>('pendingLaunchUrl', '');
    void kukuCore
      .invoke('parse_launch_deep_link', JSON.stringify({ url }))
      .then((parsedJson) => {
        const script = `window.dispatchEvent(new CustomEvent("kuku:ohos-event", { detail: { event: "remote-launch-uri", payload: ${parsedJson} } }));`;
        void this.webController.runJavaScript(script);
      })
      .catch(() => {});
  }

  build() {
    Stack() {
      // Phase H2 hardware decoder surface slot (`OH_VideoDecoder` -> `OHNativeWindow` 120Hz zero-copy)
      XComponent({
        id: 'kuku_remote_hw_surface',
        type: XComponentType.SURFACE,
        controller: this.xComponentController,
      })
        .width('100%')
        .height('100%')
        .visibility(Visibility.Hidden)

      Web({
        src: $rawfile('index.html'),
        controller: this.webController,
      })
        .javaScriptAccess(true)
        .domStorageAccess(true)
        .fileAccess(true)
        .mediaPlayGestureAccess(false)
        .backgroundColor('#0B0F19')
        .javaScriptProxy({
          object: this.jsProxy,
          name: '__KUKU_OHOS__',
          methodList: ['invoke', 'closeWindow'],
          asyncMethodList: ['invoke'],
          controller: this.webController,
        })
        .onPageEnd(() => {
          if (this.pendingLaunchUrl) {
            this.onPendingLaunchUrl();
          }
        })
        .width('100%')
        .height('100%')
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0B0F19')
  }
}
