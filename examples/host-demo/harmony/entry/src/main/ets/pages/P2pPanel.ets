import { P2pMailboxItem, P2pPeer, P2pReceivedMessage } from '@mp/sdk';
import { HostP2pController, HostP2pSnapshot } from '../host/HostP2pController';
import { HostP2pSession } from '../host/HostP2pSession';

@Component
export struct P2pPanel {
  session!: HostP2pSession;
  onClose: () => void = (): void => {};
  private controller: HostP2pController | undefined;
  @State private view: HostP2pSnapshot = new HostP2pSnapshot();
  @State private expanded: string = '';

  /** Attaches the controller to this exact ArkUI presentation. */
  aboutToAppear(): void {
    this.view = new HostP2pSnapshot();
    this.expanded = '';
    this.controller = new HostP2pController(this.session, (view: HostP2pSnapshot): void => { this.view = view; });
  }

  /** Prevents pending operations from publishing into a dismissed panel. */
  aboutToDisappear(): void {
    this.controller?.dispose();
    this.controller = undefined;
  }

  /** Renders P2P controls and the latest native operation result. */
  build() {
    Scroll() {
      Column({ space: 12 }) {
        Row({ space: 8 }) {
          Text('宿主 P2P').fontSize(22).fontWeight(FontWeight.Bold).layoutWeight(1)
          Button('关闭 P2P').id('host-p2p-close').enabled(!this.view.busy).onClick((): void => this.onClose())
        }.width('100%')
        Text(this.session.userRef).fontSize(12)
        this.peerControls()
        this.directControls()
        this.mailboxControls()
        if (this.view.status) {
          Text(this.view.status).id('host-p2p-status').fontSize(13)
        }
      }.alignItems(HorizontalAlign.Start).width('100%')
    }.align(Alignment.Top).width('100%')
  }

  /** Shows the listener and replaces any peer control whose endpoint has changed. */
  @Builder
  peerControls() {
    Row({ space: 8 }) {
      Button(this.view.listener === null ? '开始监听' : '续期监听').id('host-p2p-listen')
        .onClick((): void => { void this.controller?.listen(); })
      Button('发现设备').id('host-p2p-discover').onClick((): void => { void this.controller?.discover(); })
    }.enabled(!this.view.busy)
    if (this.view.listener !== null) {
      Text(`监听端点 ${this.view.listener.endpoint_id}`).id('host-p2p-listener').fontSize(13)
    }
    ForEach(this.view.peers, (peer: P2pPeer) => {
      Button(`连接账号 ${peer.id.account_id} 的设备 ${peer.id.device_id}`)
        .id(`host-p2p-peer-${peer.id.endpoint_id}`).enabled(!this.view.busy).width('100%')
        .onClick((): void => { void this.controller?.connect(peer.id); })
    }, (peer: P2pPeer): string => `${peer.id.account_id}:${peer.id.device_id}:${peer.id.endpoint_id}`)
    if (this.view.connected !== null) {
      Text(`当前目标设备 ${this.view.connected.device_id}`).fontSize(13)
    }
  }

  /** Sends the current draft and displays the accepted direct or offline route. */
  @Builder
  directControls() {
    Text('直连数据').fontSize(17).fontWeight(FontWeight.Medium)
    TextArea({ text: this.view.draft, placeholder: '标准 Base64 密文，最大 64 KiB' })
      .id('host-p2p-draft').height(88).maxLength(87384).enabled(!this.view.busy)
      .onChange((value: string): void => { this.controller?.setDraft(value); })
    Row({ space: 8 }) {
      Button('发送密文').id('host-p2p-send')
        .enabled(this.view.connected !== null && this.view.draft.trim().length > 0)
        .onClick((): void => { void this.controller?.send(); })
      Button('接收直连数据').id('host-p2p-receive').enabled(this.view.listener !== null)
        .onClick((): void => { void this.controller?.receive(); })
    }.enabled(!this.view.busy)
    if (this.view.receipt !== null) {
      Text(this.view.receipt.delivery === 'sent' ? '已直连送达' : '已存入对方邮箱')
        .id('host-p2p-delivery').fontSize(13)
      Text(this.view.receipt.trace_id).id('host-p2p-send-trace').fontSize(11)
    }
    ForEach(this.view.direct, (item: P2pReceivedMessage) => {
      this.payloadRow(`direct-${item.trace_id}`, item.trace_id, item.encrypted_payload_b64, item.endpoint_id)
    }, (item: P2pReceivedMessage): string => item.trace_id)
  }

  /** Keeps mailbox sync and confirmation available as independent actions. */
  @Builder
  mailboxControls() {
    Text('离线邮箱').fontSize(17).fontWeight(FontWeight.Medium)
    Row({ space: 8 }) {
      Button('同步邮箱').id('host-p2p-mailbox').onClick((): void => { void this.controller?.syncMailbox(); })
      if (this.view.mailbox.length > 0) {
        Button(`确认这 ${this.view.mailbox.length} 条`).id('host-p2p-ack')
          .onClick((): void => { void this.controller?.acknowledgeMailbox(); })
      }
    }.enabled(!this.view.busy)
    ForEach(this.view.mailbox, (item: P2pMailboxItem) => {
      this.payloadRow(`mailbox-${item.item_id}`, item.trace_id, item.encrypted_payload_b64, '')
    }, (item: P2pMailboxItem): string => item.item_id)
  }

  /** Expands the associated sender and ciphertext for the selected receipt. */
  @Builder
  payloadRow(id: string, trace: string, ciphertext: string, endpoint: string) {
    Button(trace).id(`host-p2p-${id}`).width('100%').onClick((): void => { this.expanded = this.expanded === id ? '' : id; })
    if (this.expanded === id) {
      if (endpoint) {
        Text(`发送端点 ${endpoint}`).fontSize(12)
      }
      Text(ciphertext).id(`host-p2p-bytes-${id}`).fontSize(12).copyOption(CopyOptions.LocalDevice)
    }
  }
}
