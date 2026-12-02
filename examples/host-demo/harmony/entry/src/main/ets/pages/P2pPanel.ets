import { P2pMailboxItem, P2pPeer, P2pReceivedMessage, P2pSendReceipt } from '@mp/sdk';
import { HostP2pSession } from '../host/HostP2pSession';

interface Failure {
  code?: number;
}

@Component
export struct P2pPanel {
  session!: HostP2pSession;
  onClose: () => void = (): void => {};
  private disposed: boolean = false;
  @State private registered: boolean = false;
  @State private peers: P2pPeer[] = [];
  @State private connected: string = '';
  @State private payload: string = '';
  @State private receipt: P2pSendReceipt | null = null;
  @State private direct: P2pReceivedMessage[] = [];
  @State private mailbox: P2pMailboxItem[] = [];
  @State private expanded: string = '';
  @State private status: string = '';
  @State private busy: boolean = false;

  /** Prevents late operation notices from reaching an obsolete panel. */
  aboutToDisappear(): void {
    this.disposed = true;
  }

  /** Serializes user operations and reports only the associated SDK code. */
  private run(action: () => Promise<void>): void {
    if (this.busy || this.disposed) return;
    this.status = '';
    this.busy = true;
    void action().catch((error: Failure): void => {
      if (this.disposed) return;
      const code = error?.code;
      this.status = typeof code === 'number' ? `操作失败（${code}）` : '操作失败，请核对连接或密文格式。';
    }).finally((): void => {
      if (!this.disposed) this.busy = false;
    });
  }

  build() {
    Scroll() {
      Column({ space: 12 }) {
        Row({ space: 8 }) {
          Text('宿主 P2P').fontSize(22).fontWeight(FontWeight.Bold).layoutWeight(1)
          Button('关闭 P2P').enabled(!this.busy).onClick((): void => this.onClose())
        }.width('100%')
        Text(this.session.userRef).fontSize(12)
        this.peerControls()
        this.directControls()
        this.mailboxControls()
        if (this.status) {
          Text(this.status).fontSize(13)
        }
      }.alignItems(HorizontalAlign.Start).width('100%')
    }.align(Alignment.Top).width('100%')
  }

  /** Shows certified listener and the authenticated device directory. */
  @Builder
  peerControls() {
    Row({ space: 8 }) {
      Button(this.registered ? '续期监听' : '开始监听').onClick((): void => this.run(async (): Promise<void> => {
        const peer = await this.session.listen();
        this.registered = true;
        this.status = `本机设备 ${peer.device_id} 已登记`;
      }))
      Button('发现设备').onClick((): void => this.run(async (): Promise<void> => {
        this.peers = await this.session.discover();
        this.status = `发现 ${this.peers.length} 台设备`;
      }))
    }.enabled(!this.busy)
    ForEach(this.peers, (peer: P2pPeer) => {
      Button(`连接账号 ${peer.id.account_id} 的设备 ${peer.id.device_id}`)
        .enabled(!this.busy).width('100%').onClick((): void => this.run(async (): Promise<void> => {
          await this.session.connect(peer.id);
          this.connected = peer.id.device_id;
        }))
    }, (peer: P2pPeer): string => `${peer.id.account_id}:${peer.id.device_id}`)
    if (this.connected) {
      Text(`当前目标设备 ${this.connected}`).fontSize(13)
    }
  }

  /** Sends canonical Base64 and projects direct acceptance or mailbox fallback. */
  @Builder
  directControls() {
    Text('直连数据').fontSize(17).fontWeight(FontWeight.Medium)
    TextArea({ text: this.payload, placeholder: '标准 Base64 密文，最大 64 KiB' })
      .height(88).maxLength(87384).enabled(!this.busy)
      .onChange((value: string): void => { this.payload = value; })
    Row({ space: 8 }) {
      Button('发送密文').enabled(this.connected.length > 0 && this.payload.trim().length > 0).onClick((): void => this.run(async (): Promise<void> => {
        this.receipt = await this.session.send(this.payload);
        this.payload = '';
      }))
      Button('接收直连数据').enabled(this.registered).onClick((): void => this.run(async (): Promise<void> => {
        const messages = await this.session.receive();
        this.direct = this.direct.concat(messages).slice(-20);
        this.status = `收到 ${messages.length} 条直连数据`;
      }))
    }.enabled(!this.busy)
    if (this.receipt !== null) {
      Text(this.receipt.delivery === 'sent' ? '已直连送达' : '已存入对方邮箱').fontSize(13)
      Text(this.receipt.trace_id).fontSize(11)
    }
    ForEach(this.direct, (item: P2pReceivedMessage) => {
      this.payloadRow(`direct:${item.trace_id}`, item.trace_id, item.encrypted_payload_b64)
    }, (item: P2pReceivedMessage): string => item.trace_id)
  }

  /** Keeps mailbox pull and destructive confirmation as separate actions. */
  @Builder
  mailboxControls() {
    Text('离线邮箱').fontSize(17).fontWeight(FontWeight.Medium)
    Row({ space: 8 }) {
      Button('同步邮箱').onClick((): void => this.run(async (): Promise<void> => {
        this.mailbox = await this.session.syncMailbox();
        this.status = `待处理 ${this.mailbox.length} 条`;
      }))
      if (this.mailbox.length > 0) {
        Button(`确认这 ${this.mailbox.length} 条`).onClick((): void => this.run(async (): Promise<void> => {
          const ack = await this.session.acknowledgeMailbox();
          this.mailbox = [];
          this.status = `已确认 ${ack.deleted_item_ids.length + ack.missing_item_ids.length} 条`;
        }))
      }
    }.enabled(!this.busy)
    ForEach(this.mailbox, (item: P2pMailboxItem) => {
      this.payloadRow(`mailbox:${item.item_id}`, item.trace_id, item.encrypted_payload_b64)
    }, (item: P2pMailboxItem): string => item.item_id)
  }

  /** Expands one receipt's real ciphertext when the user selects it. */
  @Builder
  payloadRow(id: string, trace: string, ciphertext: string) {
    Button(trace).width('100%').onClick((): void => { this.expanded = this.expanded === id ? '' : id; })
    if (this.expanded === id) {
      Text(ciphertext).fontSize(12).copyOption(CopyOptions.LocalDevice)
    }
  }
}
