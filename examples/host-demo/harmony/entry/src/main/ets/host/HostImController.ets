import { AppImClient, AppSession, ImHistoryMessage, ImMessageEvent, ImMessageSubscription, ImPushTokenProvider,
  ImSendStatus, MpSdk } from '@mp/sdk';

/** One visible private message, using its full-width Wire2 position. */
export class HostImRow {
  readonly sequence: string;
  readonly outgoing: boolean;
  readonly text: string;

  constructor(sequence: string, outgoing: boolean, text: string) {
    this.sequence = sequence;
    this.outgoing = outgoing;
    this.text = text;
  }
}

/** Snapshot supplied to the ArkUI page without retaining the launch credentials. */
export class HostImSnapshot {
  userId: string = '';
  conversation: string = '';
  connection: string = 'offline';
  im: string = 'disabled';
  sendStatus: ImSendStatus | null = null;
  messages: HostImRow[] = [];
}

class ChatLaunch {
  readonly appId: string;
  readonly ticket: string;
  session: AppSession | undefined;
  client: AppImClient | undefined;
  subscription: ImMessageSubscription | undefined;

  constructor(appId: string, ticket: string) {
    this.appId = appId;
    this.ticket = ticket;
  }
}

/** Compares canonical positive decimal strings without rounding their 64-bit values. */
function compareDecimal(left: string, right: string): number {
  if (left.length !== right.length) return left.length - right.length;
  return left < right ? -1 : left === right ? 0 : 1;
}

/** Produces the canonical private conversation owned by the authenticated account. */
function privateConversation(own: string, peer: string): string {
  const max = '9223372036854775807';
  if (!/^[1-9][0-9]{0,18}$/.test(peer) || compareDecimal(peer, max) > 0 || peer === own) {
    throw new Error('Invalid peer Wire2 user ID');
  }
  return compareDecimal(own, peer) < 0 ? `dm:${own}:${peer}` : `dm:${peer}:${own}`;
}

/** Reads the locator from a Push Kit click action without accepting identity or credentials. */
export function privateImNotificationReference(type: Object | undefined, reference: Object | undefined): string {
  return type === 'im' && typeof reference === 'string' && /^conv_[0-9A-Za-z]{26}$/.test(reference) ? reference : '';
}

/** Owns the signed application session displayed by the Harmony host IM panel. */
export class HostImController {
  private readonly sdk: MpSdk;
  private readonly selector: string;
  private readonly hostUserToken: string;
  private readonly nextMessageId: () => string;
  private readonly onChange: (view: HostImSnapshot) => void;
  private readonly onMessage: ((event: ImMessageEvent) => void) | undefined;
  private active: ChatLaunch | undefined;
  private opening: Promise<void> | undefined;
  private generation: number = 0;
  private view: HostImSnapshot = new HostImSnapshot();
  private latestSendId: string = '';

  constructor(sdk: MpSdk, selector: string, hostUserToken: string, nextMessageId: () => string,
    onChange: (view: HostImSnapshot) => void, onMessage?: (event: ImMessageEvent) => void) {
    this.sdk = sdk;
    this.selector = selector;
    this.hostUserToken = hostUserToken;
    this.nextMessageId = nextMessageId;
    this.onChange = onChange;
    this.onMessage = onMessage;
  }

  /** Opens one exact authorized application binding and attaches its message stream. */
  open(): Promise<void> {
    if (this.opening !== undefined) return this.opening;
    if (this.active !== undefined) return Promise.resolve();
    const generation = ++this.generation;
    this.view.connection = 'connecting';
    this.publish();
    const pending = this.openInGeneration(generation);
    this.opening = pending;
    pending.then((): void => { this.opening = undefined; }, (): void => { this.opening = undefined; });
    return pending;
  }

  /** Obtains and binds the signed receipt without publishing work from a closed generation. */
  private async openInGeneration(generation: number): Promise<void> {
    let launch: ChatLaunch | undefined;
    try {
      const plan = await this.sdk.prepareLaunch(this.selector);
      if (!plan.allowed || !plan.ticket || !plan.app_id) throw new Error('Application launch was refused');
      launch = new ChatLaunch(plan.app_id, plan.ticket);
      if (generation !== this.generation) {
        this.retire(launch);
        return;
      }
      this.active = launch;
      const session = await this.sdk.bindApp(launch.appId, {
        launchTicket: launch.ticket, hostUserToken: this.hostUserToken,
      });
      if (this.active !== launch) return;
      launch.session = session;
      const owner = launch;
      launch.subscription = session.subscribeImMessages((event: ImMessageEvent): void => this.receive(owner, event));
      const client = await session.im();
      if (this.active !== launch) return;
      launch.client = client;
      this.view.userId = client.userId();
      await this.refresh();
    } catch (error) {
      if (generation !== this.generation) return;
      this.active = undefined;
      if (launch !== undefined) this.retire(launch);
      this.reset();
      throw error;
    }
  }

  /** Opens the selected private conversation and merges committed history. */
  async selectPeer(peer: string): Promise<void> {
    this.requireOpen();
    const conversation = privateConversation(this.view.userId, peer.trim());
    if (conversation !== this.view.conversation) {
      this.view.conversation = conversation;
      this.view.messages = [];
      this.view.sendStatus = null;
      this.latestSendId = '';
      this.publish();
    }
    await this.reloadHistory();
  }

  /** Enqueues text with a stable client UUID and keeps receipts scoped to the selected peer. */
  async sendText(text: string): Promise<string> {
    const launch = this.requireOpen();
    const conversation = this.view.conversation;
    if (!conversation || !text.trim()) throw new Error('Select a peer and enter a message');
    const id = this.nextMessageId();
    await launch.client!.send(conversation, id, text);
    if (this.active === launch && this.view.conversation === conversation) {
      this.latestSendId = id;
      await this.refresh();
    }
    return id;
  }

  /** Reads current SDK health and the most recent queued message's persisted state. */
  async refresh(): Promise<void> {
    const launch = this.active;
    if (launch?.session === undefined) return;
    const readiness = launch.session.readiness();
    this.view.connection = readiness.connection;
    this.view.im = readiness.im;
    const id = this.latestSendId;
    if (id && launch.client !== undefined) {
      const receipt = await launch.client.sendStatus(id);
      if (this.active !== launch || this.latestSendId !== id) return;
      this.view.sendStatus = receipt;
    }
    if (this.active === launch) this.publish();
  }

  /** Reads one history page while retaining live messages that arrive during the request. */
  async reloadHistory(): Promise<void> {
    const launch = this.requireOpen();
    const conversation = this.view.conversation;
    if (!conversation) return;
    const page = await launch.client!.history(conversation, 50);
    if (this.active !== launch || this.view.conversation !== conversation) return;
    const rows = page.messages.map((message: ImHistoryMessage): HostImRow =>
      new HostImRow(message.conv_seq, message.outgoing, message.text ?? ''));
    this.merge(rows);
  }

  /** Suspends this transport while preserving the exact AppSession. */
  async disconnect(): Promise<void> {
    await this.requireOpen().client!.disconnect();
    await this.refresh();
  }

  /** Registers a token from the host notification provider on the current admitted device. */
  async registerPushToken(provider: ImPushTokenProvider, token: string): Promise<void> {
    await this.requireOpen().client!.registerPushToken(provider, token);
  }

  /** Resolves a notification only after the authorized session is connected and synchronized. */
  async openPushConversation(reference: string): Promise<string | null> {
    await this.open();
    const launch = this.requireOpen();
    if (launch.session!.readiness().connection !== 'online') await this.reopen(launch);
    const deadline = Date.now() + 10000;
    while (this.active === launch && launch.session!.readiness().im !== 'caught_up') {
      if (Date.now() >= deadline) throw new Error('IM catch-up timed out');
      await new Promise<void>((resolve: () => void): void => { setTimeout(resolve, 50); });
    }
    if (this.active !== launch) return null;
    const peer = await launch.client!.resolvePrivatePushPeer(reference);
    if (peer === null || this.active !== launch) return null;
    await this.selectPeer(peer);
    return this.active === launch ? peer : null;
  }

  /** Reopens the same session and refreshes the selected history on a live lease. */
  async reconnect(): Promise<void> {
    const launch = this.requireOpen();
    await this.reopen(launch);
    if (this.active === launch) await this.reloadHistory();
  }

  /** Reuses the application's current grant while replacing only its transport handle. */
  private async reopen(launch: ChatLaunch): Promise<void> {
    const client = await launch.session!.im();
    if (this.active !== launch) return;
    launch.client = client;
    await this.refresh();
  }

  /** Cancels callbacks and invalidates only the exact demo ticket. */
  async close(): Promise<void> {
    this.generation++;
    const launch = this.active;
    this.active = undefined;
    this.reset();
    if (launch !== undefined) this.retire(launch);
    await this.opening;
  }

  /** Closes the panel and revokes the trusted host account in the SDK. */
  async logout(): Promise<void> {
    await this.close();
    await this.sdk.onHostLogout();
  }

  /** Checks that the panel has a fully opened app-scoped client. */
  private requireOpen(): ChatLaunch {
    const launch = this.active;
    if (launch?.client === undefined) throw new Error('Application IM is not open');
    return launch;
  }

  /** Tears down the owned listener and verifies the receipt before closing it. */
  private retire(launch: ChatLaunch): void {
    launch.subscription?.cancel();
    const status = this.sdk.verifyLaunchTicket(launch.ticket, launch.appId);
    if (status === 0) this.sdk.closeLaunchTicket(launch.ticket, launch.appId);
    else if (status !== 1302) throw new Error('Application launch cleanup failed');
  }

  /** Discards callbacks from former sessions and merges only the selected conversation. */
  private receive(launch: ChatLaunch, event: ImMessageEvent): void {
    if (this.active !== launch) return;
    if (event.kind === 'history_required') {
      if (launch.client !== undefined) void this.reloadHistory().catch((): void => {});
      return;
    }
    this.onMessage?.(event);
    if (event.conversation === this.view.conversation && event.conv_seq !== undefined) {
      this.merge([new HostImRow(event.conv_seq, event.outgoing ?? false, event.text ?? '')]);
    }
  }

  /** Deduplicates by committed sequence and keeps the newest rows chronologically ordered. */
  private merge(rows: HostImRow[]): void {
    const bySequence = new Map<string, HostImRow>();
    for (const row of this.view.messages) bySequence.set(row.sequence, row);
    for (const row of rows) bySequence.set(row.sequence, row);
    this.view.messages = Array.from(bySequence.values())
      .sort((left: HostImRow, right: HostImRow): number => compareDecimal(left.sequence, right.sequence)).slice(-100);
    this.publish();
  }

  /** Resets visible account and message state. */
  private reset(): void {
    this.view = new HostImSnapshot();
    this.latestSendId = '';
    this.publish();
  }

  /** Supplies a detached snapshot for ArkUI state changes. */
  private publish(): void {
    const snapshot = new HostImSnapshot();
    snapshot.userId = this.view.userId;
    snapshot.conversation = this.view.conversation;
    snapshot.connection = this.view.connection;
    snapshot.im = this.view.im;
    snapshot.sendStatus = this.view.sendStatus;
    snapshot.messages = this.view.messages.slice();
    this.onChange(snapshot);
  }
}
