export interface BrowserTurnGrant {
  turnUrls: readonly string[];
  turnUsername: string;
  turnCredential: string;
  expiresAt: number;
}

interface BrowserRelayEvents {
  onCandidate(candidate: RTCIceCandidateInit): void;
  onTrack(track: MediaStreamTrack): void;
  onState?(state: RTCPeerConnectionState): void;
}

const TURN_URL = /^turns?:(?:\[[0-9a-f:.]+\]|[a-z0-9.-]+)(?::[0-9]{1,5})?(?:\?transport=(?:udp|tcp))?$/i;
const RELAY_CANDIDATE = /^candidate:(?:\S+[ \t]+){6}typ[ \t]+relay(?:[ \t]|$)/;
const MAX_REMOTE_DESCRIPTION_LENGTH = 64 * 1024;
const MAX_REMOTE_CANDIDATE_LENGTH = 1024;
const MAX_QUEUED_CANDIDATES = 128;

/** Accepts only a current authenticated TURN grant, with no direct transport fallback. */
function relayConfiguration(grant: BrowserTurnGrant): RTCConfiguration {
  if (!Number.isSafeInteger(grant.expiresAt) || grant.expiresAt <= Date.now()
      || !grant.turnUrls.length || grant.turnUrls.some((url) => !TURN_URL.test(url))
      || !grant.turnUsername || !grant.turnCredential) {
    throw new Error('A valid TURN grant is required');
  }
  return {
    iceTransportPolicy: 'relay',
    iceServers: [{ urls: [...grant.turnUrls], username: grant.turnUsername, credential: grant.turnCredential }],
  };
}

/** Checks the ICE type in its defined field, including for candidates embedded in SDP. */
function isRelayCandidate(candidate: string): boolean {
  return candidate.length <= MAX_REMOTE_CANDIDATE_LENGTH
    && !/[\r\n]/.test(candidate) && RELAY_CANDIDATE.test(candidate);
}

/** Owns one WebRTC media session. The caller delivers signals through its authenticated channel. */
export class BrowserRelayMedia {
  private readonly peer: RTCPeerConnection;
  private readonly localTracks = new Set<MediaStreamTrack>();
  private readonly pendingCandidates: RTCIceCandidateInit[] = [];
  private operations: Promise<unknown> = Promise.resolve();
  private closed = false;

  constructor(grant: BrowserTurnGrant, events: BrowserRelayEvents) {
    this.peer = new RTCPeerConnection(relayConfiguration(grant));
    this.peer.addEventListener('icecandidate', ({ candidate }) => {
      if (!this.closed && candidate && isRelayCandidate(candidate.candidate)) {
        events.onCandidate(candidate.toJSON());
      }
    });
    this.peer.addEventListener('track', ({ track }) => {
      if (!this.closed) events.onTrack(track);
    });
    this.peer.addEventListener('connectionstatechange', () => {
      if (this.closed) return;
      console.debug('im_call_relay_connection', this.peer.connectionState);
      events.onState?.(this.peer.connectionState);
    });
  }

  /** Creates the caller's offer and attaches the tracks this call will own. */
  createOffer(stream: MediaStream): Promise<string> {
    const tracks = this.takeTracks(stream);
    return this.enqueue(async () => {
      this.attach(stream, tracks);
      return this.setLocalDescription(await this.peer.createOffer());
    });
  }

  /** Accepts an authenticated offer, optionally attaching the callee's media. */
  acceptOffer(sdp: string, stream?: MediaStream): Promise<string> {
    const tracks = stream ? this.takeTracks(stream) : [];
    return this.enqueue(async () => {
      await this.setRemoteDescription('offer', sdp);
      this.requireOpen();
      if (stream) this.attach(stream, tracks);
      return this.setLocalDescription(await this.peer.createAnswer());
    });
  }

  /** Applies the answer to the outstanding local offer. */
  applyAnswer(sdp: string): Promise<void> {
    return this.enqueue(() => this.setRemoteDescription('answer', sdp));
  }

  /** Queues bounded early ICE until its remote description is present. */
  addRemoteCandidate(candidate: RTCIceCandidateInit): Promise<void> {
    const snapshot = { ...candidate };
    return this.enqueue(async () => {
      if (!isRelayCandidate(snapshot.candidate ?? '')) throw new Error('A TURN relay candidate is required');
      if (this.peer.remoteDescription) {
        await this.peer.addIceCandidate(snapshot);
      } else {
        if (this.pendingCandidates.length >= MAX_QUEUED_CANDIDATES) throw new Error('Too many pending ICE candidates');
        this.pendingCandidates.push(snapshot);
      }
    });
  }

  /** Ends negotiation and releases every local track owned by this call. */
  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.peer.close();
    this.pendingCandidates.length = 0;
    for (const track of this.localTracks) track.stop();
    this.localTracks.clear();
  }

  /** Orders description and ICE changes and keeps later work runnable after a rejected signal. */
  private enqueue<T>(run: () => Promise<T>): Promise<T> {
    const operation = this.operations.catch(() => undefined).then(async () => {
      this.requireOpen();
      const value = await run();
      this.requireOpen();
      return value;
    });
    this.operations = operation;
    return operation;
  }

  /** Rejects negotiation steps resumed after the call ended. */
  private requireOpen(): void {
    if (this.closed) throw new Error('The browser call is closed');
  }

  /** Takes ownership before queued negotiation, including media delivered after hangup. */
  private takeTracks(stream: MediaStream): MediaStreamTrack[] {
    const tracks = stream.getTracks();
    for (const track of tracks) {
      if (this.closed) track.stop();
      else this.localTracks.add(track);
    }
    return tracks;
  }

  /** Adds only the captured tracks that do not already have a sender. */
  private attach(stream: MediaStream, tracks: MediaStreamTrack[]): void {
    const attached = new Set(this.peer.getSenders().map((sender) => sender.track));
    for (const track of tracks) if (!attached.has(track)) this.peer.addTrack(track, stream);
  }

  /** Sets the browser-generated description and hands its SDP to the signaling caller. */
  private async setLocalDescription(description: RTCSessionDescriptionInit): Promise<string> {
    this.requireOpen();
    if (!description.sdp) throw new Error('The browser produced an empty call description');
    await this.peer.setLocalDescription(description);
    return description.sdp;
  }

  /** Rejects direct ICE in the description before handing it to the browser. */
  private async setRemoteDescription(type: 'offer' | 'answer', sdp: string): Promise<void> {
    if (!sdp || sdp.length > MAX_REMOTE_DESCRIPTION_LENGTH
        || sdp.split(/\r\n|\r|\n/).some((line) => line.startsWith('a=candidate:') && !isRelayCandidate(line.slice(2)))) {
      throw new Error('A valid TURN relay description is required');
    }
    await this.peer.setRemoteDescription({ type, sdp });
    for (const candidate of this.pendingCandidates.splice(0)) {
      this.requireOpen();
      await this.peer.addIceCandidate(candidate);
    }
  }
}
