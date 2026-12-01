import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { deviceInfo } from '@kit.BasicServicesKit';
import { window } from '@kit.ArkUI';
import kukuCore from 'libkuku_remote_ohos.so';

/**
 * Stage UIAbility entry for KuKu Remote on HarmonyOS NEXT (`docs/12-HARMONYOS-REMOTE-ARCHITECTURE.md`).
 * Boots the pure-Rust Tokio + KRP v1 + `frame_ws` runtime and forwards Form Kit / `kukuremote://`
 * deep links into the `ArkWeb` React 19 workspace.
 */
export default class EntryAbility extends UIAbility {
  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    AppStorage.setOrCreate<string>('kukuFilesDir', this.context.filesDir);
    this.captureLaunchWant(want);
    void kukuCore.invoke(
      'init_ohos_context',
      JSON.stringify({
        filesDir: this.context.filesDir,
        deviceType: deviceInfo.deviceType ?? 'phone',
        deviceName: deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS Device',
        osFullName: deviceInfo.osFullName ?? 'HarmonyOS NEXT',
      })
    );
  }

  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureLaunchWant(want);
  }

  private captureLaunchWant(want: Want): void {
    const uri = want?.uri ?? (want?.parameters?.['launchUrl'] as string | undefined) ?? '';
    if (uri && uri.startsWith('kukuremote://')) {
      AppStorage.setOrCreate<string>('pendingLaunchUrl', uri);
    }
  }

  onWindowStageCreate(windowStage: window.WindowStage): void {
    windowStage.getMainWindow().then((win) => {
      // Immersive layout on phone/tablet; standard resizable frame on HarmonyOS PC (`2in1`)
      if (deviceInfo.deviceType !== '2in1') {
        void win.setWindowLayoutFullScreen(true);
      }
      const topAvoid = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
      const navAvoid = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);
      AppStorage.setOrCreate<number>('safeTopPx', topAvoid.topRect.height);
      AppStorage.setOrCreate<number>('safeBottomPx', navAvoid.bottomRect.height);
    });
    windowStage.loadContent('pages/Index');
  }
}
