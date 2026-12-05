@Entry
@Component
struct RemoteAppCard {
  @LocalStorageProp('title') title: string = 'KuKu远程';
  @LocalStorageProp('subtitle') subtitle: string = '一键直连远端高刷虚拟机 · 桌面 · AI 终端';
  @LocalStorageProp('launchUrl') launchUrl: string = 'kukuremote://launch?source=form_card';
  @LocalStorageProp('secondaryTitle') secondaryTitle: string = '';
  @LocalStorageProp('secondaryLaunchUrl') secondaryLaunchUrl: string = '';
  @LocalStorageProp('shortcutCount') shortcutCount: number = 0;

  private routeToLaunchUrl(targetUrl: string): void {
    const resolved =
      targetUrl && targetUrl.startsWith('kukuremote://')
        ? targetUrl
        : 'kukuremote://launch?source=form_card';
    postCardAction(this, {
      action: 'router',
      bundleName: 'com.kukuvm.remote.hm',
      abilityName: 'EntryAbility',
      params: {
        source: 'form_card',
        launchUrl: resolved,
      },
    });
  }

  private refreshShortcuts(): void {
    postCardAction(this, {
      action: 'message',
      params: {
        action: 'refresh',
      },
    });
  }

  build() {
    Column() {
      Row() {
        Text('KUKU REMOTE')
          .fontSize(10)
          .fontWeight(FontWeight.Medium)
          .fontColor('#38BDF8')
          .letterSpacing(0.6)
        Blank()
        Text(this.shortcutCount > 0 ? `120Hz · ${this.shortcutCount}` : '120Hz')
          .fontSize(10)
          .fontColor('#94A3B8')
          .onClick(() => {
            this.refreshShortcuts();
          })
      }
      .width('100%')

      // Separate non-nested hit targets so tapping `secondaryTitle` never bubbles into `launchUrl`!
      Column() {
        Text(this.title)
          .fontSize(15)
          .fontWeight(FontWeight.Bold)
          .fontColor('#F8FAFC')
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
        Text(this.subtitle)
          .fontSize(11)
          .fontColor('#94A3B8')
          .margin({ top: 4 })
          .maxLines(2)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .width('100%')
      .layoutWeight(1)
      .justifyContent(FlexAlign.Center)
      .onClick(() => {
        this.routeToLaunchUrl(this.launchUrl);
      })

      if (this.secondaryTitle.length > 0 && this.secondaryLaunchUrl.length > 0) {
        Row() {
          Text(`快捷直达 · ${this.secondaryTitle}`)
            .fontSize(11)
            .fontColor('#E2E8F0')
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
        }
        .width('100%')
        .padding({ left: 8, right: 8, top: 5, bottom: 5 })
        .backgroundColor('#1E293B')
        .borderRadius(8)
        .onClick(() => {
          this.routeToLaunchUrl(this.secondaryLaunchUrl);
        })
      }
    }
    .width('100%')
    .height('100%')
    .padding(12)
    .alignItems(HorizontalAlign.Start)
    .justifyContent(FlexAlign.SpaceBetween)
    .backgroundColor('#0F172A')
  }
}
