@Entry
@Component
struct RemoteAppCard {
  @LocalStorageProp('title') title: string = 'KuKu远程';
  @LocalStorageProp('subtitle') subtitle: string = '远端高刷虚拟机 · 桌面 · AI 终端';
  @LocalStorageProp('launchUrl') launchUrl: string = 'kukuremote://launch?source=form_card';

  build() {
    Column() {
      Text(this.title)
        .fontSize(15)
        .fontWeight(FontWeight.Bold)
        .fontColor('#F8FAFC')
      Text(this.subtitle)
        .fontSize(11)
        .fontColor('#94A3B8')
        .margin({ top: 6 })
        .maxLines(2)
    }
    .width('100%')
    .height('100%')
    .padding(14)
    .alignItems(HorizontalAlign.Start)
    .justifyContent(FlexAlign.SpaceBetween)
    .backgroundColor('#0F172A')
    .onClick(() => {
      postCardAction(this, {
        action: 'router',
        bundleName: 'com.kukuvm.remote.hm',
        abilityName: 'EntryAbility',
        params: {
          source: 'form_card',
          launchUrl: this.launchUrl,
        },
      });
    })
  }
}
