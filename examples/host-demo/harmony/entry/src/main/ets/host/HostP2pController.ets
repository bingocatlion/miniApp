import { P2pMailboxAcknowledgement, P2pMailboxItem, P2pPeer, P2pPeerId, P2pReceivedMessage, P2pSendReceipt } from '@mp/sdk';
import { HostP2pSession } from './HostP2pSession';

interface HostP2pFailure {
  code?: number;
}

/** One detached view of the current presentation's listener, messages and controls. */
export class HostP2pSnapshot {
  listener: P2pPeerId | null = null;
  peers: P2pPeer[] = [];
  connected: P2pPeerId | null = null;
  draft: string = '';
  receipt: P2pSendReceipt | null = null;
  direct: P2pReceivedMessage[] = [];
  mailbox: P2pMailboxItem[] = [];
  status: string = '';
  busy: boolean = false;
}

/** Owns the visible operations for one authorized native P2P presentation. */
export class HostP2pController {
  private view: HostP2pSnapshot = new HostP2pSnapshot();
  private disposed: boolean = false;
  private readonly session: HostP2pSession;
  private readonly onChange: (view: HostP2pSnapshot) => void;

  constructor(session: HostP2pSession, onChange: (view: HostP2pSnapshot) => void) {
    this.session = session;
    this.onChange = onChange;
  }

  /** Registers or renews this device's certified listener. */
  listen(): Promise<void> {
    return this.run(() => this.session.listen(), (peer: P2pPeerId): void => {
      this.view.listener = peer;
      this.view.status = `本机设备 ${peer.device_id} 已登记`;
    });
  }

  /** Replaces the peer list with the latest authenticated directory. */
  discover(): Promise<void> {
    return this.run(() => this.session.discover(), (peers: P2pPeer[]): void => {
      this.view.peers = peers;
      this.view.status = `发现 ${peers.length} 台设备`;
    });
  }

  /** Selects a destination only after the SDK authenticates that endpoint. */
  connect(peer: P2pPeerId): Promise<void> {
    return this.run(() => this.session.connect(peer), (): void => {
      this.view.connected = peer;
      this.view.status = '已建立直连';
    });
  }

  /** Retains the exact entered Base64 while the editor is enabled. */
  setDraft(draft: string): void {
    if (this.disposed || this.view.busy || this.view.draft === draft) return;
    this.view.draft = draft;
    this.publish();
  }

  /** Clears a draft after native acceptance, preserving it on failure. */
  send(): Promise<void> {
    if (this.view.connected === null || !this.view.draft.trim()) return Promise.resolve();
    const draft = this.view.draft;
    return this.run(() => this.session.send(draft), (receipt: P2pSendReceipt): void => {
      this.view.receipt = receipt;
      this.view.draft = '';
    });
  }

  /** Drains authenticated direct messages into the same bounded history as the panel. */
  receive(): Promise<void> {
    return this.run(() => this.session.receive(), (messages: P2pReceivedMessage[]): void => {
      this.view.direct = this.view.direct.concat(messages).slice(-20);
      this.view.status = `收到 ${messages.length} 条直连数据`;
    });
  }

  /** Displays a pending mailbox batch without acknowledging it. */
  syncMailbox(): Promise<void> {
    return this.run(() => this.session.syncMailbox(), (items: P2pMailboxItem[]): void => {
      this.view.mailbox = items;
      this.view.status = `待处理 ${items.length} 条`;
    });
  }

  /** Acknowledges the displayed batch and retains the display on retryable failure. */
  acknowledgeMailbox(): Promise<void> {
    if (this.view.mailbox.length === 0) return Promise.resolve();
    return this.run(() => this.session.acknowledgeMailbox(), (result: P2pMailboxAcknowledgement): void => {
      this.view.mailbox = [];
      this.view.status = `已确认 ${result.deleted_item_ids.length + result.missing_item_ids.length} 条`;
    });
  }

  /** Releases the panel snapshot and suppresses any pending operation's completion. */
  dispose(): void {
    this.disposed = true;
    this.view = new HostP2pSnapshot();
  }

  /** Serializes UI operations and publishes only results owned by this presentation. */
  private async run<T>(operation: () => Promise<T>, commit: (value: T) => void): Promise<void> {
    if (this.view.busy || this.disposed) return;
    this.view.status = '';
    this.view.busy = true;
    this.publish();
    try {
      const result = await operation();
      if (!this.disposed) commit(result);
    } catch (error) {
      if (!this.disposed) {
        const failure = error as HostP2pFailure;
        const code = failure?.code;
        this.view.status = typeof code === 'number' ? `操作失败（${code}）` : '操作失败，请核对连接或密文格式。';
      }
    } finally {
      if (!this.disposed) {
        this.view.busy = false;
        this.publish();
      }
    }
  }

  /** Separates ArkUI state from in-place changes inside an asynchronous operation. */
  private publish(): void {
    const snapshot = new HostP2pSnapshot();
    snapshot.listener = this.view.listener;
    snapshot.peers = this.view.peers.slice();
    snapshot.connected = this.view.connected;
    snapshot.draft = this.view.draft;
    snapshot.receipt = this.view.receipt;
    snapshot.direct = this.view.direct.slice();
    snapshot.mailbox = this.view.mailbox.slice();
    snapshot.status = this.view.status;
    snapshot.busy = this.view.busy;
    this.onChange(snapshot);
  }
}
