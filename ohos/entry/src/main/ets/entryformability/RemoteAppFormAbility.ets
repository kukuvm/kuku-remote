import { formBindingData, FormExtensionAbility, formInfo } from '@kit.FormKit';
import { Want } from '@kit.AbilityKit';

/**
 * HarmonyOS 2×2 / 2×4 Desktop Service Card (`docs/12` §2.2).
 * Equivalent to iOS `WidgetKit`: lets HarmonyOS users launch remote `KuKuVM` Android apps
 * in 1 tap straight from the HarmonyOS home screen.
 */
export default class RemoteAppFormAbility extends FormExtensionAbility {
  onAddForm(want: Want): formBindingData.FormBindingData {
    const params = (want?.parameters ?? {}) as Record<string, Object>;
    const title = typeof params['appName'] === 'string' && params['appName'].length > 0
      ? String(params['appName'])
      : 'KuKu远程';
    const launchUrl = typeof params['launchUrl'] === 'string' && params['launchUrl'].startsWith('kukuremote://')
      ? String(params['launchUrl'])
      : 'kukuremote://launch?source=form_card';
    return formBindingData.createFormBindingData({
      title,
      subtitle: '点击直达远端虚拟机与电脑桌面',
      launchUrl,
    });
  }

  onAcquireFormState(_want: Want): formInfo.FormState {
    return formInfo.FormState.READY;
  }
}
