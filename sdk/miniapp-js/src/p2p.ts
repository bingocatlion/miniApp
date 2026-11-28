import { fromWire, record, type Fields } from './case.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'

export interface P2pPeer { peerId: string; displayName: string; sameUser: boolean }
export interface P2pPeerEvent { kind: 'found' | 'lost'; peerId: string }

/** Creates the host's peer-to-peer facade. */
export function createP2p(runtime: SdkRuntime) {
  return {
    /** Returns nearby peers visible to the host. */
    async discover(options: { timeoutMs?: number } = {}): Promise<P2pPeer[]> {
      const { peers } = await runtime.invoke<{ peers: Fields[] }>('MPP2P', 'discover', options)
      return peers.map(peer => fromWire('MPP2P.discover', peer) as unknown as P2pPeer)
    },
    /** Opens an encrypted connection to a previously discovered peer. */
    async connect(peerId: string) {
      const { connId, encryption } = await runtime.invoke<{ connId: string; encryption: 'e2ee' }>('MPP2P', 'connect', { peerId })
      return createConnection(runtime, peerId, connId, encryption)
    },
    /** Observes peer discovery and expiry. */
    onPeer(listener: (event: P2pPeerEvent) => void) {
      return runtime.subscribe('MPP2P', {}, packet => {
        if (packet.kind === 'peer' && typeof packet.peerId === 'string' && (packet.state === 'found' || packet.state === 'lost')) {
          listener({ kind: packet.state, peerId: packet.peerId })
        }
      })
    },
    mailbox: {
      /** Receives pending messages for the host's current account. */
      sync: (options: { limit?: number } = {}) => runtime.invoke<{ received: number; pending: number }>('MPP2P', 'mailboxSync', options),
    },
  }
}

/** Binds sends and callbacks to one host connection and disconnects by peer ID. */
function createConnection(runtime: SdkRuntime, peerId: string, connId: string, encryption: 'e2ee') {
  return {
    get connId() { return connId },
    get encryption() { return encryption },
    /** Sends a virtual file reference or forwards an opaque application payload. */
    send(payload: unknown) {
      const file = record(payload)
      const args = file && Object.keys(file).length === 1 && Object.prototype.hasOwnProperty.call(file, 'filePath')
        && typeof file.filePath === 'string' ? { filePath: file.filePath } : { payload }
      return runtime.invoke<{ delivery: 'sent' | 'queued' }>('MPP2P', 'send', { connId, ...args })
    },
    /** Delivers messages addressed to this connection ID. */
    onMessage(listener: (payload: unknown) => void) {
      return runtime.subscribe('MPP2P', {}, packet => {
        if (packet.kind === 'message' && packet.connId === connId) listener(packet.payload)
      })
    },
    /** Closes the current peer connection on the host. */
    async close(): Promise<void> { await runtime.invoke('MPP2P', 'disconnect', { peerId }) },
  }
}

export type P2pConnection = ReturnType<typeof createConnection>

/** The p2p facade for the current mini-program launch. */
export const p2p = createP2p(sharedRuntime)
