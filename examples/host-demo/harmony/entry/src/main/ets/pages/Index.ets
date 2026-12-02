import { DMPApp, DMPPage, DMPPhotoPreview } from '@didi-dimina/dimina';
import { common } from '@kit.AbilityKit';
import { MpSdk } from '@mp/sdk';
import { MpMiniProgramHost, MpMiniProgramLaunch, registerMpExtModules } from '@mp/sdk-dimina';
import { HostImController, HostImRow, HostImSnapshot } from '../host/HostImController';
import { importProfile, newDemoMessageId, openProfile } from '../host/HostDemoKit';
import { HostP2pSession } from '../host/HostP2pSession';
import { P2pPanel } from './P2pPanel';

interface HostFailure {
  code?: number;
}

@Entry
@Component
struct Index {
  private readonly paths: NavPathStack = new NavPathStack();
  private sdk: MpSdk | undefined;
  private chat: HostImController | undefined;
  private p2p: HostP2pSession | undefined;
  private bindP2p: (() => Promise<HostP2pSession>) | undefined;
  private host: MpMiniProgramHost | undefined;
  private launch: MpMiniProgramLaunch | undefined;
  private shown: boolean = false;
  private disposed: boolean = false;
  private timer: number = -1;
  private operation: Promise<void> | undefined;
  private detaching: Promise<void> | undefined;
  private polling: Promise<void> | undefined;

  @State private appId: string = '';
  @State private hasP2p: boolean = false;
  @State private p2pOpen: boolean = false;
  @State private busy: boolean = false;
  @State private notice: string = '';
  @State private view: HostImSnapshot = new HostImSnapshot();
  @State private peer: string = '';
  @State private text: string = '';

  /** Reports only an SDK code and host-owned label. */
  private failure(error: HostFailure): void {
    this.notice = typeof error?.code === 'number' ? `操作失败（${error.code}）` : '操作失败，请核对当前配置及连接。';
  }

  /** Runs one visible action and gives teardown a way to wait for it. */
  private perform(action: () => Promise<void>): void {
    if (this.operation !== undefined || this.disposed) return;
    this.busy = true;
    this.notice = '';
    const latest = this.polling ?? Promise.resolve();
    const task = latest.then(action).catch((error: HostFailure): void => this.failure(error)).finally((): void => {
      this.operation = undefined;
      this.busy = false;
    });
    this.operation = task;
  }

  /** Imports test credentials and constructs both clients with the same configured SDK. */
  private async configure(): Promise<void> {
    const context = getContext(this) as common.UIAbilityContext;
    const profile = await importProfile(context);
    if (profile === undefined || this.disposed) return;
    await this.releaseSdk();
    if (this.disposed) return;
    const sdk = await openProfile(context, profile);
    this.sdk = sdk;
    this.chat = new HostImController(sdk, profile.app_id, profile.host_user_token, newDemoMessageId,
      (view: HostImSnapshot): void => { this.view = view; });
    this.host = new MpMiniProgramHost(sdk, (app: DMPApp, ticket: string): void => {
      app.router.init(this.paths);
      registerMpExtModules(app, sdk, ticket);
    });
    this.appId = profile.app_id;
    this.hasP2p = sdk.readiness().modules.includes('MPP2P');
    if (this.hasP2p) {
      const selector = profile.app_id;
      const account = profile.host_user_token;
      this.bindP2p = (): Promise<HostP2pSession> => HostP2pSession.bind(sdk, selector, account);
    }
  }

  /** Presents the authorized release and retires it if it already detached while opening. */
  private async openMiniProgram(): Promise<void> {
    const host = this.host;
    if (host === undefined || this.launch !== undefined) return;
    await this.chat?.close();
    this.launch = await host.startMiniProgram(getContext(this) as common.UIAbilityContext, this.appId, '演示小程序');
    await this.retireDetached();
  }

  /** Opens an admitted P2P presentation after leaving the private messaging panel. */
  private async openP2p(): Promise<void> {
    const bind = this.bindP2p;
    if (bind === undefined || this.p2pOpen) return;
    await this.chat?.close();
    this.p2p = await bind();
    this.p2pOpen = true;
  }

  /** Releases the exact P2P ticket and returns to the host launch controls. */
  private async closeP2p(): Promise<void> {
    this.p2p?.close();
    this.p2p = undefined;
    this.p2pOpen = false;
  }

  /** Retires the exact ticket when Dimina's outermost route returns to the host. */
  private async retireDetached(): Promise<void> {
    if (this.detaching !== undefined) return this.detaching;
    if (!this.shown || this.paths.size() !== 0 || this.launch === undefined) return;
    const launch = this.launch;
    this.launch = undefined;
    this.detaching = launch.containerDidClose().finally((): void => { this.detaching = undefined; });
    await this.detaching;
  }

  /** Refreshes queued send receipts and native health while the host panel is visible. */
  private resumeHost(): void {
    this.shown = true;
    void this.retireDetached().catch((error: HostFailure): void => this.failure(error));
    if (this.timer < 0) {
      this.timer = setInterval((): void => {
        if (this.busy || this.polling !== undefined || this.chat === undefined || !this.view.userId) return;
        this.polling = this.chat.refresh().catch((error: HostFailure): void => this.failure(error)).finally((): void => {
          this.polling = undefined;
        });
      }, 1500);
    }
  }

  /** Pauses polling while Dimina or another destination is visible. */
  private pauseHost(): void {
    this.shown = false;
    if (this.timer >= 0) clearInterval(this.timer);
    this.timer = -1;
  }

  /** Closes the owned ticket and frees native state when replacing or releasing the SDK. */
  private async releaseSdk(): Promise<void> {
    const sdk = this.sdk;
    if (sdk === undefined) return;
    const launch = this.launch;
    const chat = this.chat;
    this.launch = undefined;
    this.chat = undefined;
    this.host = undefined;
    this.sdk = undefined;
    this.bindP2p = undefined;
    this.hasP2p = false;
    this.appId = '';
    this.view = new HostImSnapshot();
    this.peer = '';
    this.text = '';
    try {
      try {
        try {
          await this.closeP2p();
        } finally {
          this.p2p = undefined;
          this.p2pOpen = false;
          await this.detaching;
          await launch?.close();
        }
      } finally {
        await chat?.close();
      }
    } finally {
      try {
        await sdk.shutdown();
      } finally {
        sdk.free();
      }
    }
  }

  /** Retires the host only after the current UI operation settles. */
  aboutToDisappear(): void {
    this.disposed = true;
    this.pauseHost();
    const task = this.operation ?? this.polling ?? Promise.resolve();
    void task.then((): Promise<void> => this.releaseSdk()).catch((): void => {});
  }

  build() {
    Navigation(this.paths) {
      NavDestination() {
        if (this.p2pOpen && this.p2p !== undefined) {
          Column({ space: 8 }) {
            P2pPanel({
              session: this.p2p,
              onClose: (): void => this.perform((): Promise<void> => this.closeP2p()),
            }).layoutWeight(1)
            if (this.notice) {
              Text(this.notice).fontSize(13)
            }
          }.padding(16).width('100%').height('100%')
        } else {
          this.hostPanel()
        }
      }
      .hideTitleBar(true)
      .onShown((): void => this.resumeHost())
      .onHidden((): void => this.pauseHost())
    }
    .mode(NavigationMode.Stack)
    .hideBackButton(true)
    .hideToolBar(true)
    .hideTitleBar(true)
    .navDestination(this.diminaRoute)
  }

  /** Maps the pinned Dimina page and preview destinations on its own navigation stack. */
  @Builder
  diminaRoute(name: string, params: Map<string, Object>) {
    if (name === DMPPage.ROUTE_NAME) {
      DMPPage({ uri: name, param: params })
    } else if (name === DMPPhotoPreview.ROUTE_NAME) {
      DMPPhotoPreview({ uri: name, param: params })
    }
  }

  /** Renders launch controls and a bounded, chronological private conversation. */
  @Builder
  hostPanel() {
    Column({ space: 12 }) {
      Text('小程序与 IM').fontSize(26).fontWeight(FontWeight.Bold)
      Row({ space: 8 }) {
        Button('导入配置').onClick((): void => this.perform((): Promise<void> => this.configure()))
        if (this.appId) {
          Button('打开小程序').onClick((): void => this.perform((): Promise<void> => this.openMiniProgram()))
        }
      }.enabled(!this.busy)
      if (this.appId) {
        Text(this.appId).fontSize(13)
        if (this.hasP2p) {
          Button('打开 P2P').enabled(!this.busy).onClick((): void => this.perform((): Promise<void> => this.openP2p()))
        }
        if (!this.view.userId) {
          Button('连接私聊').enabled(!this.busy).onClick((): void => this.perform(async (): Promise<void> => {
            await this.chat?.open();
          }))
        } else {
          this.chatPanel()
        }
      }
      if (this.notice) {
        Text(this.notice).fontColor('#A42A23').fontSize(13)
      }
    }.padding(16).alignItems(HorizontalAlign.Start).width('100%').height('100%')
  }

  /** Renders health, peer selection, history, outbox status and text composition. */
  @Builder
  chatPanel() {
    Text(`账号 ${this.view.userId} · ${this.view.connection} / ${this.view.im}`).fontSize(13)
    Row({ space: 8 }) {
      Button('恢复连接').onClick((): void => this.perform(async (): Promise<void> => { await this.chat?.reconnect(); }))
      Button('断开').onClick((): void => this.perform(async (): Promise<void> => { await this.chat?.disconnect(); }))
      Button('退出').onClick((): void => this.perform(async (): Promise<void> => {
        await this.chat?.logout();
        await this.releaseSdk();
      }))
    }.enabled(!this.busy)
    Row({ space: 8 }) {
      TextInput({ text: this.peer, placeholder: '对方的 Wire2 用户 ID' })
        .type(InputType.Number).layoutWeight(1).maxLength(19).onChange((value: string): void => { this.peer = value; })
      Button('打开会话').onClick((): void => this.perform(async (): Promise<void> => {
        await this.chat?.selectPeer(this.peer);
      }))
    }.enabled(!this.busy)
    if (this.view.conversation) {
      Row({ space: 8 }) {
        Text(this.view.conversation).fontSize(11).layoutWeight(1)
        Button('刷新历史').enabled(!this.busy).onClick((): void => this.perform(async (): Promise<void> => {
          await this.chat?.reloadHistory();
        }))
      }
      List({ space: 6 }) {
        ForEach(this.view.messages, (item: HostImRow) => {
          ListItem() {
            Text(`${item.outgoing ? '我' : '对方'}  ${item.text}`)
              .fontSize(15).padding(10).width('100%')
              .backgroundColor(item.outgoing ? '#E6F0FF' : '#F2F4F7').borderRadius(6)
          }
        }, (item: HostImRow): string => item.sequence)
      }.layoutWeight(1).width('100%')
      if (this.view.sendStatus !== null) {
        Text(`发送 ${this.view.sendStatus.state}`).fontSize(12)
      }
      Row({ space: 8 }) {
        TextInput({ text: this.text, placeholder: '输入文字消息' })
          .layoutWeight(1).onChange((value: string): void => { this.text = value; })
        Button('发送').enabled(this.text.trim().length > 0).onClick((): void => this.perform(async (): Promise<void> => {
          await this.chat?.sendText(this.text);
          this.text = '';
        }))
      }.enabled(!this.busy)
    }
  }
}
