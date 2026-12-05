import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { display, window } from '@kit.ArkUI';
import { fileIo } from '@kit.CoreFileKit';
import kukuCore from 'libkuku_remote_ohos.so';
import kukuOhosNdk from 'libkuku_ohos_ndk.so';
import { detectHarmonyDeviceType, OhosShellBridge } from '../common/OhosShellBridge';

/**
 * Stage UIAbility entry for KuKu Remote on HarmonyOS NEXT (`docs/12-HARMONYOS-REMOTE-ARCHITECTURE.md`).
 * Boots the pure-Rust Tokio + KRP v1 + `frame_ws` runtime, probes H2/H3/H4 OpenHarmony NDK modules
 * via runtime `dlopen`, coordinates `onForeground`/`onBackground` power & H3 continuous-task keep-alive,
 * manages multi-window / `2in1` PC geometry, and routes cold/warm `kukuremote://launch` & Form Kit
 * deep links into `ArkWeb`.
 */
export default class EntryAbility extends UIAbility {
  private launchEpochCounter: number = 0;

  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    const formFactor = detectHarmonyDeviceType();
    AppStorage.setOrCreate<string>('kukuFilesDir', this.context.filesDir);
    AppStorage.setOrCreate<string>('kukuDeviceType', formFactor);
    AppStorage.setOrCreate<boolean>('appInForeground', true);
    AppStorage.setOrCreate<number>('pendingLaunchEpoch', 0);

    let dispWidth = 1080;
    let dispHeight = 2400;
    let maxHz = 120;
    try {
      const disp = display.getDefaultDisplaySync();
      if (disp.width > 0 && disp.height > 0) {
        dispWidth = disp.width;
        dispHeight = disp.height;
      }
      if (disp.refreshRate > 0) {
        maxHz = Math.round(disp.refreshRate);
      }
    } catch (_) {}

    void kukuCore
      .invoke(
        'init_ohos_context',
        JSON.stringify({
          filesDir: this.context.filesDir,
          deviceType: formFactor,
          deviceName: deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS Device',
          osFullName: deviceInfo.osFullName ?? 'HarmonyOS NEXT',
          displayWidth: dispWidth,
          displayHeight: dispHeight,
          maxRefreshHz: maxHz,
        })
      )
      .then(() => {
        try {
          kukuOhosNdk.initDeviceCapabilities(formFactor);
          if (formFactor === '2in1') {
            kukuOhosNdk.updatePcDisplayGeometry(
              0,
              0,
              dispWidth,
              dispHeight,
              0,
              0,
              dispWidth,
              dispHeight
            );
          }
        } catch (_) {}
        void OhosShellBridge.shared().syncAllDisplaysToNative();
      })
      .catch(() => {});

    this.captureLaunchWant(want);
  }

  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureLaunchWant(want);
  }

  onForeground(): void {
    AppStorage.setOrCreate<boolean>('appInForeground', true);
    void OhosShellBridge.shared().onAppForeground(this.context);
  }

  onBackground(): void {
    AppStorage.setOrCreate<boolean>('appInForeground', false);
    void OhosShellBridge.shared().onAppBackground(this.context);
  }

  private bumpLaunchEpoch(): void {
    this.launchEpochCounter += 1;
    AppStorage.setOrCreate<number>('pendingLaunchEpoch', this.launchEpochCounter);
  }

  private captureLaunchWant(want: Want): void {
    const paramLaunchUrl = want?.parameters?.['launchUrl'];
    const uriCandidate =
      (typeof paramLaunchUrl === 'string' && paramLaunchUrl.length > 0
        ? paramLaunchUrl
        : want?.uri) ?? '';

    if (uriCandidate.startsWith('kukuremote://')) {
      AppStorage.setOrCreate<string>('pendingLaunchUrl', uriCandidate);
      void kukuCore.invoke('push_launch_deep_link', JSON.stringify({ url: uriCandidate }));
      this.bumpLaunchEpoch();
      return;
    }

    if (
      uriCandidate.startsWith('file://') &&
      (uriCandidate.toLowerCase().endsWith('.apk') || uriCandidate.toLowerCase().endsWith('.apks'))
    ) {
      const stagedPath = this.stageSharedPackageUri(uriCandidate);
      if (stagedPath.length > 0) {
        AppStorage.setOrCreate<string>('pendingPackagePath', stagedPath);
        void kukuCore.invoke('push_opened_package_path', JSON.stringify({ path: stagedPath }));
        this.bumpLaunchEpoch();
      }
    }
  }

  private stageSharedPackageUri(fileUriStr: string): string {
    try {
      const incomingDir = `${this.context.filesDir}/incoming_pkg`;
      if (!fileIo.accessSync(incomingDir)) {
        fileIo.mkdirSync(incomingDir);
      }
      const lower = fileUriStr.toLowerCase();
      const ext = lower.endsWith('.apks') ? '.apks' : '.apk';
      const destPath = `${incomingDir}/shared-${Date.now()}${ext}`;
      const srcFile = fileIo.openSync(fileUriStr, fileIo.OpenMode.READ_ONLY);
      try {
        const dstFile = fileIo.openSync(
          destPath,
          fileIo.OpenMode.CREATE | fileIo.OpenMode.TRUNC | fileIo.OpenMode.WRITE_ONLY
        );
        try {
          fileIo.copyFileSync(srcFile.fd, dstFile.fd);
        } finally {
          fileIo.closeSync(dstFile);
        }
      } finally {
        fileIo.closeSync(srcFile);
      }
      return destPath;
    } catch (_) {
      return '';
    }
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    const formFactor = detectHarmonyDeviceType();
    windowStage
      .getMainWindow()
      .then((win) => {
        OhosShellBridge.shared().attachMainWindow(win, formFactor);
      })
      .catch(() => {});
    windowStage.loadContent('pages/Index');
  }

  onWindowStageDestroy(): void {
    try {
      kukuOhosNdk.releasePcModifiers();
    } catch (_) {}
    OhosShellBridge.shared().detachMainWindow();
  }

  onDestroy(): void {
    try {
      kukuOhosNdk.releasePcModifiers();
    } catch (_) {}
    void OhosShellBridge.shared().stopScreenShareAssist(this.context);
  }
}
