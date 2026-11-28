import { requestId } from './bridge.js'
import { fromWire, record, toWire, type Fields } from './case.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'

export type ImConnectionState = 'connecting' | 'online' | 'degraded' | 'offline'
export interface ImContent { text?: string; fileId?: string; stickerId?: string }
export interface ImMessage {
  messageId: string
  sessionId: string
  sender?: { kind: 'user' | 'agent' | 'system'; openid?: string; name?: string }
  content: ImContent
  sentAt: string
}
export interface ImDialog {
  sessionId: string
  type?: 'support' | 'notify' | 'group'
  unread: number
  lastMessage?: ImMessage
}
export interface ImPeer { kind: 'support' | 'notify'; name: string; avatarUrl?: string }

/** Creates the mini-program's IM facade. */
export function createIm(runtime: SdkRuntime) {
  return {
    /** Opens an authorized support or notification session with the host. */
    async open(options: { type: 'support' | 'notify'; encryption?: 'none' | 'e2ee' }) {
      const { sessionId, peer } = await runtime.invoke<{ sessionId: string; peer?: Fields }>('MPIM', 'open', options)
      return createSession(runtime, sessionId, peer && fromWire('MPIM.open', peer) as unknown as ImPeer)
    },
    /** Reads dialog metadata and converts the optional embedded message. */
    async dialogs(options: { cursor?: string; limit?: number } = {}): Promise<{ items: ImDialog[]; nextCursor: string | null }> {
      const { items, nextCursor } = await runtime.invoke<{ items: Fields[]; nextCursor: string | null }>('MPIM', 'dialogs', options)
      return { items: items.map(item => {
        const { lastMessage, ...dialog } = fromWire('MPIM.dialogs', item) as unknown as Omit<ImDialog, 'lastMessage'> & { lastMessage?: Fields }
        return { ...dialog, lastMessage: lastMessage && message(lastMessage, dialog.sessionId) }
      }), nextCursor }
    },
    /** Watches the IM transport state without binding to a particular session. */
    onConnection(listener: (state: ImConnectionState) => void) {
      return runtime.subscribe('MPIM', {}, packet => {
        if (packet.kind === 'connection') listener(packet.state as ImConnectionState)
      })
    },
    group: {
      /** Opens a group using the host-issued session. */
      async open(groupId: string) {
        const { sessionId } = await runtime.invoke<{ sessionId: string }>('MPIM', 'groupOpen', { groupId })
        return createSession(runtime, sessionId)
      },
      /** Requests a new group with its display title and initial member IDs. */
      create: ({ title, members }: { title: string; members?: string[] }) =>
        runtime.invoke<{ groupId: string }>('MPIM', 'groupCreate', { name: title, memberIds: members }),
      /** Invites the specified members to the group. */
      async invite(groupId: string, openids: string[]): Promise<void> {
        await runtime.invoke('MPIM', 'groupInvite', { groupId, memberIds: openids })
      },
      /** Leaves the group through the host's membership route. */
      async leave(groupId: string): Promise<void> { await runtime.invoke('MPIM', 'groupLeave', { groupId }) },
    },
  }
}

/** Binds every conversation operation to the host-returned session ID. */
function createSession(runtime: SdkRuntime, sessionId: string, peer?: ImPeer) {
  return {
    get sessionId() { return sessionId },
    get peer() { return peer },
    /** Sends application content with a caller-supplied or newly generated idempotency ID. */
    send(content: ImContent, options: { clientMessageId?: string } = {}) {
      return runtime.invoke<{ messageId: string; sentAt: string }>('MPIM', 'send', {
        sessionId, clientMessageId: options.clientMessageId ?? requestId(),
        content: toWire('MPIM.send', { ...content }),
      })
    },
    /** Loads an ordered slice of history for this session. */
    async history(options: { before?: string; limit?: number } = {}): Promise<{ items: ImMessage[]; hasMore: boolean }> {
      const { items, hasMore } = await runtime.invoke<{ items: Fields[]; hasMore: boolean }>('MPIM', 'history', { ...options, sessionId })
      return { items: items.map(item => message(item, sessionId)), hasMore }
    },
    /** Delivers messages only for this session. */
    onMessage(listener: (value: ImMessage) => void) {
      return runtime.subscribe('MPIM', { sessionId }, packet => {
        const body = record(packet.message)
        if (packet.kind === 'message' && packet.sessionId === sessionId && body) listener(message(body, sessionId))
      })
    },
    /** Marks messages through the optional boundary as read. */
    async markRead(upTo?: string): Promise<void> { await runtime.invoke('MPIM', 'markRead', { sessionId, upTo }) },
    /** Closes this session on the host. */
    async close(): Promise<void> { await runtime.invoke('MPIM', 'close', { sessionId }) },
  }
}

/** Converts a typed IM message without touching opaque metadata values. */
function message(body: Fields, sessionId: string): ImMessage {
  const fields = fromWire('MPIM.onEvent', body)
  const content = fromWire('MPIM.onEvent', record(fields.content) ?? {})
  return { ...fields, content, sessionId } as unknown as ImMessage
}

export type ImSession = ReturnType<typeof createSession>

/** The im facade for the current mini-program launch. */
export const im = createIm(sharedRuntime)
