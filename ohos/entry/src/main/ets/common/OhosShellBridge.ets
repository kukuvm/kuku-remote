import { abilityAccessCtrl, common, Permissions, Want, wantAgent } from '@kit.AbilityKit';
import { backgroundTaskManager } from '@kit.BackgroundTasksKit';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { display, window } from '@kit.ArkUI';
import { vibrator } from '@kit.SensorServiceKit';
import kukuCore from 'libkuku_remote_ohos.so';
import kukuOhosNdk from 'libkuku_ohos_ndk.so';

export type HarmonyDeviceFormFactor = 'phone' | 'tablet' | '2in1';

export interface SafeAreaInsetsVp {
  top: number;
  bottom: number;
  left: number;
  right: number;
}

interface NativeScreenCaptureStats {
  active?: boolean;
  userCanceled?: boolean;
}

interface OhosDisplayTargetWire {
  id: string;
  name: string;
  origin_x: number;
  origin_y: number;
  width: number;
  height: number;
  refresh_hz: number;
}

export function detectHarmonyDeviceType(): HarmonyDeviceFormFactor {
  const raw = (deviceInfo.deviceType ?? 'phone').toLowerCase();
  if (raw === '2in1') {
    return '2in1';
  }
  if (raw === 'tablet') {
    return 'tablet';
  }
  return 'phone';
}

function pxToVpSafe(px: number): number {
  if (px <= 0) {
    return 0;
  }
  try {
    const disp = display.getDefaultDisplaySync();
    const density = disp.densityPixels > 0 ? disp.densityPixels : 3.0;
    return Math.round((px / density) * 10) / 10;
  } catch (_) {
    return Math.round((px / 3.0) * 10) / 10;
  }
}

export class OhosShellBridge {
  private static instance: OhosShellBridge | null = null;
  private mainWin: window.Window | null = null;
  private bgKeepAliveActive: boolean = false;
  private screenCaptureActive: boolean = false;
  private desiredKeepScreenOn: boolean = false;
  private inForeground: boolean = true;
  private windowModeTag: string = 'fullscreen';
  private insetsVp: SafeAreaInsetsVp = { top: 0, bottom: 0, left: 0, right: 0 };
  private metricsListener: ((insets: SafeAreaInsetsVp, windowMode: string) => void) | null = null;
  private lifecycleListener: ((foreground: boolean, screenShareActive: boolean) => void) | null =
    null;

  static shared(): OhosShellBridge {
    if (!OhosShellBridge.instance) {
      OhosShellBridge.instance = new OhosShellBridge();
    }
    return OhosShellBridge.instance;
  }

  attachMainWindow(win: window.Window, formFactor: HarmonyDeviceFormFactor): void {
    this.mainWin = win;

    if (formFactor === '2in1') {
      this.windowModeTag = 'pc_freeform';
      try {
        void win.setWindowLimits({
          minWidth: 960,
          minHeight: 620,
        });
      } catch (_) {}
    } else {
      this.windowModeTag = 'immersive';
      try {
        void win.setWindowLayoutFullScreen(true);
      } catch (_) {}
    }

    this.setSystemBarLight(false);
    this.refreshSafeAreaInsets();
    if (this.inForeground && this.desiredKeepScreenOn) {
      this.applyWindowKeepScreenOn(true);
    }

    try {
      win.on('avoidAreaChange', () => {
        this.refreshSafeAreaInsets();
      });
    } catch (_) {}

    try {
      win.on('windowSizeChange', (sz) => {
        this.refreshSafeAreaInsets();
        this.syncDisplayMetricsToNative(sz.width, sz.height);
        void this.syncAllDisplaysToNative();
      });
    } catch (_) {}

    try {
      win.on('windowStatusChange', (status) => {
        this.windowModeTag = this.mapWindowStatus(status, formFactor);
        this.refreshSafeAreaInsets();
      });
    } catch (_) {}

    try {
      const disp = display.getDefaultDisplaySync();
      this.syncDisplayMetricsToNative(disp.width, disp.height, disp.refreshRate);
    } catch (_) {}
    void this.syncAllDisplaysToNative();
  }

  detachMainWindow(): void {
    if (this.mainWin) {
      try {
        this.mainWin.off('avoidAreaChange');
        this.mainWin.off('windowSizeChange');
        this.mainWin.off('windowStatusChange');
      } catch (_) {}
    }
    this.mainWin = null;
  }

  setMetricsListener(cb: ((insets: SafeAreaInsetsVp, windowMode: string) => void) | null): void {
    this.metricsListener = cb;
    if (cb) {
      cb(this.insetsVp, this.windowModeTag);
    }
  }

  setLifecycleListener(
    cb: ((foreground: boolean, screenShareActive: boolean) => void) | null
  ): void {
    this.lifecycleListener = cb;
    if (cb) {
      cb(this.inForeground, this.reconcileNativeScreenShareState());
    }
  }

  isAppInForeground(): boolean {
    return this.inForeground;
  }

  getSafeAreaInsetsVp(): SafeAreaInsetsVp {
    return this.insetsVp;
  }

  getWindowModeTag(): string {
    return this.windowModeTag;
  }

  /**
   * Reconciles ArkTS `screenCaptureActive` against live C++ NDK `OH_AVScreenCapture` state so user
   * cancellations from the HarmonyOS system recording pill are reflected immediately.
   */
  reconcileNativeScreenShareState(): boolean {
    try {
      const raw = kukuOhosNdk.getScreenCaptureStats();
      const parsed = JSON.parse(raw) as NativeScreenCaptureStats;
      if (typeof parsed.active === 'boolean') {
        this.screenCaptureActive = parsed.active;
      }
    } catch (_) {}
    return this.screenCaptureActive;
  }

  /**
   * Handles Stage `onBackground`: pauses idle keep-screen-on / webview polling when not sharing
   * screen, while preserving the continuous background task whenever H3 screen-share assist is active!
   */
  async onAppBackground(ctx: common.UIAbilityContext): Promise<void> {
    this.inForeground = false;
    const sharing = this.reconcileNativeScreenShareState();

    if (sharing) {
      await this.startContinuousKeepAlive(ctx);
    } else {
      await this.stopContinuousKeepAlive(ctx);
      this.applyWindowKeepScreenOn(false);
    }

    if (this.lifecycleListener) {
      this.lifecycleListener(false, sharing);
    }
    void kukuCore.invoke(
      'notify_app_lifecycle',
      JSON.stringify({ foreground: false, screenShareActive: sharing })
    );
  }

  /**
   * Handles Stage `onForeground`: restores keep-screen-on, refreshes foldable / multi-display
   * geometry, reconciles H3 screen-share status, and wakes silent-upgrade / NIC checks if needed.
   */
  async onAppForeground(ctx: common.UIAbilityContext): Promise<void> {
    this.inForeground = true;
    if (this.desiredKeepScreenOn) {
      this.applyWindowKeepScreenOn(true);
    }
    this.refreshSafeAreaInsets();
    void this.syncAllDisplaysToNative();

    const sharing = this.reconcileNativeScreenShareState();
    if (!sharing && this.bgKeepAliveActive) {
      await this.stopContinuousKeepAlive(ctx);
    }
    if (detectHarmonyDeviceType() === '2in1') {
      try {
        kukuOhosNdk.queryPcInputInjectionStatus();
      } catch (_) {}
    }

    if (this.lifecycleListener) {
      this.lifecycleListener(true, sharing);
    }
    void kukuCore.invoke(
      'notify_app_lifecycle',
      JSON.stringify({ foreground: true, screenShareActive: sharing })
    );
  }

  private mapWindowStatus(status: window.WindowStatusType, formFactor: HarmonyDeviceFormFactor): string {
    switch (status) {
      case window.WindowStatusType.FULL_SCREEN:
        return 'fullscreen';
      case window.WindowStatusType.MAXIMIZE:
        return 'maximized';
      case window.WindowStatusType.FLOATING:
        return formFactor === '2in1' ? 'pc_freeform' : 'floating';
      case window.WindowStatusType.SPLIT_SCREEN:
        return 'split';
      case window.WindowStatusType.MINIMIZE:
        return 'minimized';
      default:
        return formFactor === '2in1' ? 'pc_freeform' : 'immersive';
    }
  }

  refreshSafeAreaInsets(): void {
    const win = this.mainWin;
    if (!win) {
      return;
    }
    try {
      const sysAvoid = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_SYSTEM);
      const cutoutAvoid = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_CUTOUT);
      const navAvoid = win.getWindowAvoidArea(window.AvoidAreaType.TYPE_NAVIGATION_INDICATOR);

      const topPx = Math.max(sysAvoid.topRect.height, cutoutAvoid.topRect.height);
      const bottomPx = Math.max(
        sysAvoid.bottomRect.height,
        navAvoid.bottomRect.height,
        cutoutAvoid.bottomRect.height
      );
      const leftPx = Math.max(sysAvoid.leftRect.width, cutoutAvoid.leftRect.width);
      const rightPx = Math.max(sysAvoid.rightRect.width, cutoutAvoid.rightRect.width);

      this.insetsVp = {
        top: pxToVpSafe(topPx),
        bottom: pxToVpSafe(bottomPx),
        left: pxToVpSafe(leftPx),
        right: pxToVpSafe(rightPx),
      };
      AppStorage.setOrCreate<number>('safeTopVp', this.insetsVp.top);
      AppStorage.setOrCreate<number>('safeBottomVp', this.insetsVp.bottom);
      if (this.metricsListener) {
        this.metricsListener(this.insetsVp, this.windowModeTag);
      }
    } catch (_) {}
  }

  async syncAllDisplaysToNative(): Promise<void> {
    const formFactor = detectHarmonyDeviceType();
    try {
      const all = await display.getAllDisplays();
      if (!all || all.length === 0) {
        return;
      }
      const targets: Array<OhosDisplayTargetWire> = [];
      let minX = 0;
      let minY = 0;
      let maxRight = 0;
      let maxBottom = 0;
      let offsetCursorX = 0;

      for (let i = 0; i < all.length; i++) {
        const d = all[i];
        const w = d.width > 0 ? Math.round(d.width) : 1920;
        const h = d.height > 0 ? Math.round(d.height) : 1080;
        const hz = d.refreshRate > 0 ? Math.round(d.refreshRate) : 120;
        const ox = offsetCursorX;
        const oy = 0;
        offsetCursorX += w;

        if (i === 0) {
          minX = ox;
          minY = oy;
          maxRight = ox + w;
          maxBottom = oy + h;
        } else {
          minX = Math.min(minX, ox);
          minY = Math.min(minY, oy);
          maxRight = Math.max(maxRight, ox + w);
          maxBottom = Math.max(maxBottom, oy + h);
        }

        targets.push({
          id: `display-${i}`,
          name: d.name && d.name.length > 0 ? d.name : `Display ${i + 1}`,
          origin_x: ox,
          origin_y: oy,
          width: w,
          height: h,
          refresh_hz: hz,
        });
      }

      if (formFactor === '2in1' && targets.length > 0) {
        const primary = targets[0];
        kukuOhosNdk.updatePcDisplayGeometry(
          primary.origin_x,
          primary.origin_y,
          primary.width,
          primary.height,
          minX,
          minY,
          Math.max(primary.width, maxRight - minX),
          Math.max(primary.height, maxBottom - minY)
        );
      }

      const primaryDisp = targets[0];
      void kukuCore.invoke(
        'init_ohos_context',
        JSON.stringify({
          deviceType: formFactor,
          displayWidth: primaryDisp.width,
          displayHeight: primaryDisp.height,
          maxRefreshHz: primaryDisp.refresh_hz,
          displays: targets,
        })
      );
    } catch (_) {}
  }

  private syncDisplayMetricsToNative(widthPx: number, heightPx: number, refreshRateHz?: number): void {
    const w = widthPx > 0 ? Math.round(widthPx) : 1080;
    const h = heightPx > 0 ? Math.round(heightPx) : 2400;
    let hz = refreshRateHz && refreshRateHz > 0 ? Math.round(refreshRateHz) : 120;
    if (!refreshRateHz) {
      try {
        const d = display.getDefaultDisplaySync();
        if (d.refreshRate > 0) {
          hz = Math.round(d.refreshRate);
        }
      } catch (_) {}
    }
    void kukuCore.invoke(
      'init_ohos_context',
      JSON.stringify({
        filesDir: AppStorage.get<string>('kukuFilesDir') ?? '',
        deviceType: detectHarmonyDeviceType(),
        deviceName: deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS Device',
        osFullName: deviceInfo.osFullName ?? 'HarmonyOS NEXT',
        displayWidth: w,
        displayHeight: h,
        maxRefreshHz: hz,
      })
    );
  }

  startWindowDragging(): void {
    const win = this.mainWin;
    if (!win) {
      return;
    }
    try {
      void win.startMoving();
    } catch (_) {}
  }

  setFullscreen(enabled: boolean): void {
    const win = this.mainWin;
    if (!win) {
      return;
    }
    const formFactor = detectHarmonyDeviceType();
    try {
      if (formFactor === '2in1') {
        if (enabled) {
          void win.maximize(window.MaximizePresentation.ENTER_IMMERSIVE);
        } else {
          void win.recover();
        }
      } else {
        void win.setWindowLayoutFullScreen(true);
        void win.setWindowSystemBarEnable(enabled ? [] : ['status', 'navigation']);
      }
      this.refreshSafeAreaInsets();
    } catch (_) {}
  }

  /**
   * Coordinates native HarmonyOS `window.Orientation` for phone/tablet controllers:
   * - `auto`: `AUTO_ROTATION_RESTRICTED` (`0°` / `+90°` / `-90°` obeying Control Center Auto-Rotate)
   * - `auto_landscape` / `manual_landscape`: `USER_ROTATION_LANDSCAPE` (temporarily enters landscape
   *   and automatically yields back to Control Center Auto-Rotate across `0°` / `+90°` / `-90°`
   *   upon physical device rotation; falls back to `AUTO_ROTATION_LANDSCAPE`)
   * - `manual_portrait`: `USER_ROTATION_PORTRAIT` (temporarily snaps to portrait and yields back to
   *   Control Center Auto-Rotate across `0°` / `+90°` / `-90°` upon physical rotation)
   * - `landscape`: `AUTO_ROTATION_LANDSCAPE` (`+90°` and `-90°` sensor landscape)
   * - `portrait`: `PORTRAIT`
   */
  setScreenOrientation(orientation: string): void {
    const win = this.mainWin;
    if (!win || detectHarmonyDeviceType() === '2in1') {
      return;
    }
    const norm = (orientation ?? 'auto').trim().toLowerCase();
    try {
      let target: window.Orientation = window.Orientation.AUTO_ROTATION_RESTRICTED;
      let fallbackTarget: window.Orientation = window.Orientation.AUTO_ROTATION_RESTRICTED;
      if (norm === 'auto_landscape' || norm === 'manual_landscape') {
        target = window.Orientation.USER_ROTATION_LANDSCAPE;
        fallbackTarget = window.Orientation.AUTO_ROTATION_LANDSCAPE;
      } else if (norm === 'manual_portrait') {
        target = window.Orientation.USER_ROTATION_PORTRAIT;
        fallbackTarget = window.Orientation.AUTO_ROTATION_RESTRICTED;
      } else if (norm === 'landscape') {
        target = window.Orientation.AUTO_ROTATION_LANDSCAPE;
        fallbackTarget = window.Orientation.LANDSCAPE;
      } else if (norm === 'portrait') {
        target = window.Orientation.PORTRAIT;
        fallbackTarget = window.Orientation.PORTRAIT;
      }
      void win
        .setPreferredOrientation(target)
        .then(() => {
          this.refreshSafeAreaInsets();
        })
        .catch(() => {
          void win
            .setPreferredOrientation(fallbackTarget)
            .then(() => {
              this.refreshSafeAreaInsets();
            })
            .catch(() => {});
        });
    } catch (_) {}
  }

  setKeepScreenOn(enabled: boolean): void {
    this.desiredKeepScreenOn = enabled;
    if (this.inForeground || !enabled) {
      this.applyWindowKeepScreenOn(enabled);
    }
  }

  private applyWindowKeepScreenOn(enabled: boolean): void {
    const win = this.mainWin;
    if (!win) {
      return;
    }
    try {
      void win.setWindowKeepScreenOn(enabled);
    } catch (_) {}
  }

  setSystemBarLight(light: boolean): void {
    const win = this.mainWin;
    if (!win) {
      return;
    }
    try {
      const contentColor = light ? '#0F172A' : '#F8FAFC';
      void win.setWindowSystemBarProperties({
        statusBarColor: '#00000000',
        navigationBarColor: '#00000000',
        statusBarContentColor: contentColor,
        navigationBarContentColor: contentColor,
      });
    } catch (_) {}
  }

  async copyTextToPasteboard(text: string): Promise<boolean> {
    try {
      const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text);
      const sysBoard = pasteboard.getSystemPasteboard();
      await sysBoard.setData(data);
      void kukuCore.invoke('sync_local_clipboard_cache', JSON.stringify({ text }));
      return true;
    } catch (_) {
      return false;
    }
  }

  async readTextFromPasteboard(): Promise<string> {
    try {
      const sysBoard = pasteboard.getSystemPasteboard();
      const has = await sysBoard.hasData();
      if (!has) {
        return '';
      }
      const data = await sysBoard.getData();
      const txt = data.getPrimaryText() ?? '';
      if (txt.length > 0) {
        void kukuCore.invoke('sync_local_clipboard_cache', JSON.stringify({ text: txt }));
      }
      return txt;
    } catch (_) {
      return '';
    }
  }

  triggerVibration(kindOrDuration?: string | number): void {
    let durationMs = 18;
    if (typeof kindOrDuration === 'number' && kindOrDuration > 0) {
      durationMs = Math.min(Math.max(Math.round(kindOrDuration), 8), 400);
    } else if (typeof kindOrDuration === 'string') {
      switch (kindOrDuration) {
        case 'heavy':
        case 'error':
          durationMs = 48;
          break;
        case 'medium':
        case 'warning':
          durationMs = 28;
          break;
        case 'success':
          durationMs = 22;
          break;
        default:
          durationMs = 14;
          break;
      }
    }
    try {
      void vibrator
        .startVibration(
          { type: 'time', duration: durationMs },
          { id: 0, usage: 'touch' }
        )
        .catch(() => {});
    } catch (_) {}
  }

  async ensureCameraPermission(ctx: common.UIAbilityContext): Promise<boolean> {
    try {
      const atManager = abilityAccessCtrl.createAtManager();
      const perms: Array<Permissions> = ['ohos.permission.CAMERA'];
      const res = await atManager.requestPermissionsFromUser(ctx, perms);
      return res.authResults.length > 0 && res.authResults[0] === 0;
    } catch (_) {
      return false;
    }
  }

  async startScreenShareAssist(ctx: common.UIAbilityContext): Promise<boolean> {
    let width = 1280;
    let height = 720;
    let fps = 60;
    try {
      const d = display.getDefaultDisplaySync();
      if (d.width > 0 && d.height > 0) {
        const longEdge = Math.max(d.width, d.height);
        const scale = longEdge > 1920 ? 1920 / longEdge : 1.0;
        width = Math.max(320, Math.round((d.width * scale) / 2) * 2);
        height = Math.max(320, Math.round((d.height * scale) / 2) * 2);
      }
      if (d.refreshRate >= 90) {
        fps = 60;
      }
    } catch (_) {}

    const rc = kukuOhosNdk.startScreenCapture(width, height, fps, 8_000_000);
    if (rc === 0) {
      this.screenCaptureActive = true;
      await this.startContinuousKeepAlive(ctx);
      return true;
    }
    return false;
  }

  async stopScreenShareAssist(ctx: common.UIAbilityContext): Promise<void> {
    if (this.screenCaptureActive || this.reconcileNativeScreenShareState()) {
      kukuOhosNdk.stopScreenCapture();
      this.screenCaptureActive = false;
    }
    await this.stopContinuousKeepAlive(ctx);
  }

  /**
   * Starts the HarmonyOS Background Tasks Kit continuous task keeping H3 `OH_AVScreenCapture` +
   * KRP v1 streaming alive when the user switches to the home screen or another app during assist.
   */
  async startContinuousKeepAlive(ctx: common.UIAbilityContext): Promise<void> {
    if (this.bgKeepAliveActive) {
      return;
    }
    try {
      const wantAgentInfo: wantAgent.WantAgentInfo = {
        wants: [
          {
            bundleName: ctx.abilityInfo?.bundleName ?? 'com.kukuvm.remote.hm',
            abilityName: ctx.abilityInfo?.name ?? 'EntryAbility',
          },
        ],
        actionType: wantAgent.OperationType.START_ABILITY,
        requestCode: 0,
        wantAgentFlags: [wantAgent.WantAgentFlags.UPDATE_PRESENT_FLAG],
      };
      const agent = await wantAgent.getWantAgent(wantAgentInfo);
      try {
        const bgModes: Array<string> = [
          'audioRecording',
          'multiDeviceConnection',
          'dataTransfer',
        ];
        await backgroundTaskManager.startBackgroundRunning(ctx, bgModes, agent);
      } catch (_) {
        await backgroundTaskManager.startBackgroundRunning(
          ctx,
          backgroundTaskManager.BackgroundMode.DATA_TRANSFER,
          agent
        );
      }
      this.bgKeepAliveActive = true;
    } catch (_) {}
  }

  async stopContinuousKeepAlive(ctx: common.UIAbilityContext): Promise<void> {
    if (!this.bgKeepAliveActive) {
      return;
    }
    try {
      await backgroundTaskManager.stopBackgroundRunning(ctx);
    } catch (_) {}
    this.bgKeepAliveActive = false;
  }

  requestDesktopOrScreenPermission(ctx: common.UIAbilityContext, kind: string): void {
    const formFactor = detectHarmonyDeviceType();
    if (kind === 'input' || kind === 'accessibility') {
      if (formFactor === '2in1') {
        kukuOhosNdk.requestPcInputInjection();
      } else {
        this.openAppSystemSettings(ctx);
      }
      return;
    }
    void this.startScreenShareAssist(ctx);
  }

  openExternalBrowser(ctx: common.UIAbilityContext, url: string): void {
    if (!url.startsWith('https://') && !url.startsWith('http://')) {
      return;
    }
    const want: Want = {
      action: 'ohos.want.action.viewData',
      entities: ['entity.system.browsable'],
      uri: url,
    };
    void ctx.startAbility(want).catch(() => {});
  }

  openAppSystemSettings(ctx: common.UIAbilityContext): void {
    const appBundle = ctx.abilityInfo?.bundleName ?? 'com.kukuvm.remote.hm';
    const primaryWant: Want = {
      action: 'ohos.settings.application.details',
      uri: 'application_info_entry',
      parameters: {
        pushParams: appBundle,
      },
    };
    ctx.startAbility(primaryWant).catch(() => {
      const fallbackWant: Want = {
        bundleName: 'com.ohos.settings',
        abilityName: 'com.ohos.settings.MainAbility',
        uri: 'application_info_entry',
        parameters: {
          pushParams: appBundle,
        },
      };
      void ctx.startAbility(fallbackWant).catch(() => {});
    });
  }
}
