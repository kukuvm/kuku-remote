import { formBindingData, FormExtensionAbility, formInfo, formProvider } from '@kit.FormKit';
import { Want } from '@kit.AbilityKit';
import { fileIo } from '@kit.CoreFileKit';

interface PersistedShortcutItem {
  app_name?: string;
  launch_url?: string;
}

interface CardMessagePayload {
  action?: string;
}

interface CardViewModel {
  title: string;
  subtitle: string;
  launchUrl: string;
  secondaryTitle: string;
  secondaryLaunchUrl: string;
  shortcutCount: number;
}

/**
 * HarmonyOS 2×2 / 2×4 Desktop Service Card (`docs/12` §2.2).
 * Reads pinned shortcuts from `saved_shortcuts.json`, supports on-demand `onFormEvent` refresh,
 * and routes 1-tap `kukuremote://launch` intents to `EntryAbility` (`onCreate` & `onNewWant`).
 */
export default class RemoteAppFormAbility extends FormExtensionAbility {
  private buildCardModel(want?: Want): CardViewModel {
    const params = (want?.parameters ?? {}) as Record<string, Object>;
    let title =
      typeof params['appName'] === 'string' && String(params['appName']).length > 0
        ? String(params['appName'])
        : '';
    let launchUrl =
      typeof params['launchUrl'] === 'string' && String(params['launchUrl']).startsWith('kukuremote://')
        ? String(params['launchUrl'])
        : '';
    let secondaryTitle = '';
    let secondaryLaunchUrl = '';
    let count = 0;

    try {
      const scPath = `${this.context.filesDir}/saved_shortcuts.json`;
      if (fileIo.accessSync(scPath)) {
        const raw = fileIo.readTextSync(scPath);
        const parsed = JSON.parse(raw) as Array<PersistedShortcutItem>;
        if (Array.isArray(parsed) && parsed.length > 0) {
          count = parsed.length;
          const latest = parsed[parsed.length - 1];
          if (!title && latest.app_name) {
            title = latest.app_name;
          }
          if (!launchUrl && latest.launch_url && latest.launch_url.startsWith('kukuremote://')) {
            launchUrl = latest.launch_url;
          }
          if (parsed.length >= 2) {
            const prev = parsed[parsed.length - 2];
            if (prev.app_name && prev.launch_url && prev.launch_url.startsWith('kukuremote://')) {
              secondaryTitle = prev.app_name;
              secondaryLaunchUrl = prev.launch_url;
            }
          }
        }
      }
    } catch (_) {}

    if (!title) {
      title = 'KuKu远程';
    }
    if (!launchUrl) {
      launchUrl = 'kukuremote://launch?source=form_card';
    }
    const subtitle =
      count > 0
        ? `已固定 ${count} 个远端快捷应用 · 点击一键直连`
        : '一键直连远端高刷虚拟机 · 桌面 · AI 终端';

    return {
      title,
      subtitle,
      launchUrl,
      secondaryTitle,
      secondaryLaunchUrl,
      shortcutCount: count,
    };
  }

  onAddForm(want: Want): formBindingData.FormBindingData {
    return formBindingData.createFormBindingData(this.buildCardModel(want));
  }

  onUpdateForm(formId: string): void {
    const data = formBindingData.createFormBindingData(this.buildCardModel());
    void formProvider.updateForm(formId, data).catch(() => {});
  }

  onFormEvent(formId: string, message: string): void {
    let shouldRefresh = true;
    try {
      const parsed = JSON.parse(message) as CardMessagePayload;
      shouldRefresh = !parsed.action || parsed.action === 'refresh';
    } catch (_) {}
    if (shouldRefresh) {
      const data = formBindingData.createFormBindingData(this.buildCardModel());
      void formProvider.updateForm(formId, data).catch(() => {});
    }
  }

  onAcquireFormState(_want: Want): formInfo.FormState {
    return formInfo.FormState.READY;
  }
}
