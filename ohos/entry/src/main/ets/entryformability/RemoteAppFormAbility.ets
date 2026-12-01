import { formBindingData, FormExtensionAbility, formInfo } from '@kit.FormKit';
import { Want } from '@kit.AbilityKit';

/**
 * HarmonyOS 2×2 / 2×4 Desktop Service Card (`docs/12` §2.2).
 * Equivalent to iOS `WidgetKit`: lets HarmonyOS users launch remote `KuKuVM` Android apps
 * in 1 tap straight from the HarmonyOS home screen.
 */
export default class RemoteAppFormAbility extends FormExtensionAbility {
  onAddForm(_want: Want): formBindingData.FormBindingData {
    return formBindingData.createFormBindingData({
      title: 'KuKu远程',
      subtitle: '点击直达远端虚拟机与电脑桌面',
    });
  }

  onAcquireFormState(_want: Want): formInfo.FormState {
    return formInfo.FormState.READY;
  }
}
