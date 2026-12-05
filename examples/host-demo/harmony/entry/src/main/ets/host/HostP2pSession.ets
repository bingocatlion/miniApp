import {
  AppP2pClient, AppP2pConnection, AppP2pMailboxBatch, MpSdk, P2pMailboxAcknowledgement, P2pMailboxItem,
  P2pPeer, P2pPeerEvent, P2pPeerId, P2pPeerSubscription, P2pReceivedMessage, P2pSendReceipt,
} from '@mp/sdk';
import { ciphertextBase64 } from './HostP2pPayload';

/** Retires an exact owned ticket. A ticket already revoked or expired is closed. */
function retireTicket(sdk: MpSdk, appId: string, ticket: string): void {
  const status = sdk.verifyLaunchTicket(ticket, appId);
  if (status === 1302) return;
  if (status !== 0) throw new Error('P2P launch cleanup failed');
  try {
    sdk.closeLaunchTicket(ticket, appId);
  } catch (error) {
    if (sdk.verifyLaunchTicket(ticket, appId) !== 1302) throw error;
  }
}

/** Demo-owned application binding, selected connection and explicit mailbox batch. */
export class HostP2pSession {
  readonly userRef: string;
  private readonly sdk: MpSdk;
  private readonly appId: string;
  private readonly ticket: string;
  private readonly client: AppP2pClient;
  private connection: AppP2pConnection | undefined;
  private mailbox: AppP2pMailboxBatch | undefined;
  private closed: boolean = false;

  private constructor(sdk: MpSdk, appId: string, ticket: string, userRef: string, client: AppP2pClient) {
    this.sdk = sdk;
    this.appId = appId;
    this.ticket = ticket;
    this.userRef = userRef;
    this.client = client;
  }

  /** Obtains one authorized native client and releases its ticket if binding or opening fails. */
  static async bind(sdk: MpSdk, selector: string, hostUserToken: string): Promise<HostP2pSession> {
    const plan = await sdk.prepareLaunch(selector);
    if (!plan.allowed || !plan.app_id || !plan.ticket) throw new Error('Application launch was refused');
    const appId = plan.app_id;
    const ticket = plan.ticket;
    try {
      if (sdk.verifyLaunchTicket(ticket, appId) !== 0) throw new Error('Invalid P2P application launch');
      const app = await sdk.bindApp(appId, { launchTicket: ticket, hostUserToken: hostUserToken });
      const client = await app.p2p();
      return new HostP2pSession(sdk, appId, ticket, app.userRef(), client);
    } catch (error) {
      retireTicket(sdk, appId, ticket);
      throw error;
    }
  }

  /** Starts or renews the scoped certified listener. */
  async listen(): Promise<P2pPeerId> {
    this.ensureOpen();
    return this.client.listen();
  }

  /** Returns the current application's authenticated directory. */
  async discover(): Promise<P2pPeer[]> {
    this.ensureOpen();
    return this.client.discover();
  }

  /** Observes this application's peer directory until cancellation or close. */
  onPeer(listener: (event: P2pPeerEvent) => void): P2pPeerSubscription {
    this.ensureOpen();
    return this.client.onPeer(listener);
  }

  /** Commits a new target after authentication and release of the previous handle. */
  async connect(peer: P2pPeerId): Promise<void> {
    this.ensureOpen();
    const connection = await this.client.connect(peer);
    try {
      this.ensureOpen();
      await this.connection?.close();
      this.ensureOpen();
    } catch (error) {
      await connection.close();
      throw error;
    }
    this.connection = connection;
  }

  /** Sends the exact ciphertext using the active connection or its mailbox fallback. */
  async send(text: string): Promise<P2pSendReceipt> {
    this.ensureOpen();
    if (this.connection === undefined) throw new Error('Connect an authenticated peer first');
    return this.connection.send(ciphertextBase64(text));
  }

  /** Drains the local certified listener's accepted direct messages. */
  async receive(): Promise<P2pReceivedMessage[]> {
    this.ensureOpen();
    return this.client.receive();
  }

  /** Pulls a batch without deleting items. A new pull supersedes the previous batch. */
  async syncMailbox(): Promise<P2pMailboxItem[]> {
    this.ensureOpen();
    const batch = await this.client.mailboxSync(10);
    this.ensureOpen();
    const items = batch.items();
    this.mailbox = items.length > 0 ? batch : undefined;
    return items;
  }

  /** Confirms only the latest displayed batch, retaining it if acknowledgement fails. */
  async acknowledgeMailbox(): Promise<P2pMailboxAcknowledgement> {
    this.ensureOpen();
    const selected = this.mailbox;
    if (selected === undefined) throw new Error('No pending mailbox batch');
    const acknowledgement = await selected.acknowledge();
    if (this.mailbox === selected) this.mailbox = undefined;
    return acknowledgement;
  }

  /** Closes only this presentation and discards its retained handles. */
  close(): void {
    if (this.closed) return;
    retireTicket(this.sdk, this.appId, this.ticket);
    this.connection = undefined;
    this.mailbox = undefined;
    this.closed = true;
  }

  /** Refuses operations on a session that the UI already closed. */
  private ensureOpen(): void {
    if (this.closed) throw new Error('P2P session is closed');
  }
}
