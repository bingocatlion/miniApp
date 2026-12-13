/** Makes synthetic media and observes the browser's native WebRTC connections. Runs inside the page. */
export function createObservedCallMedia() {
  const captures = [];
  const peers = [];
  window.RTCPeerConnection = new Proxy(window.RTCPeerConnection, {
    construct(Target, args) {
      const peer = new Target(...args);
      peers.push(peer);
      return peer;
    },
  });
  return {
    captures, peers,
    /** Generates camera and microphone tracks following the user's real UI action. */
    capture({ audio, video }) {
      const canvas = document.createElement('canvas');
      canvas.width = 64;
      canvas.height = 64;
      const draw = canvas.getContext('2d');
      const camera = canvas.captureStream(10);
      let tick = 0;
      const paint = () => { draw.fillStyle = ++tick % 2 ? '#398073' : '#af3c2a'; draw.fillRect(0, 0, 64, 64); };
      const timer = setInterval(paint, 100);
      paint();
      const sound = new AudioContext();
      const oscillator = sound.createOscillator();
      const destination = sound.createMediaStreamDestination();
      oscillator.connect(destination);
      oscillator.start();
      void sound.resume();
      const stream = new MediaStream([...(audio ? destination.stream.getTracks() : []), ...(video ? camera.getTracks() : [])]);
      if (!video) camera.getTracks().forEach((track) => track.stop());
      if (!audio) destination.stream.getTracks().forEach((track) => track.stop());
      captures.push({ stream, timer, sound });
      return stream;
    },
    /** Reads actual inbound RTP, the chosen ICE pair and attached remote media. */
    async statistics() {
      const counters = { audio: 0, video: 0 };
      if (!peers.length) return counters;
      const stats = await peers.at(-1).getStats();
      for (const item of stats.values()) {
        if (item.type === 'inbound-rtp' && item.kind in counters) counters[item.kind] += item.bytesReceived ?? 0;
      }
      const transport = [...stats.values()].find((item) => item.type === 'transport' && item.selectedCandidatePairId);
      const pair = stats.get(transport?.selectedCandidatePairId);
      const attached = document.querySelector('dialog video')?.srcObject?.getTracks().map((track) => track.kind).sort() ?? [];
      return { ...counters, selected: [stats.get(pair?.localCandidateId)?.candidateType, stats.get(pair?.remoteCandidateId)?.candidateType], attached };
    },
    /** Confirms that the application released its own RTC connections and media tracks. */
    released() {
      return peers.length > 0 && captures.length > 0 && peers.every((peer) => peer.connectionState === 'closed')
        && captures.every(({ stream }) => stream.getTracks().every((track) => track.readyState === 'ended'));
    },
    /** Stops the fixture's canvas loop and Web Audio generators. */
    async releaseGenerators() {
      for (const { timer, sound } of captures) {
        clearInterval(timer);
        if (sound.state !== 'closed') await sound.close();
      }
    },
  };
}

/** Installs native media instrumentation on each document within one isolated browser device. */
export async function observeRealBrowserCallMedia(context) {
  await context.addInitScript({ content: `${createObservedCallMedia.toString()}
    if (navigator.mediaDevices) {
      window.callMediaFixture = createObservedCallMedia();
      Object.defineProperty(navigator.mediaDevices, 'getUserMedia', { configurable: true,
        async value(constraints) { return window.callMediaFixture.capture(constraints); }
      });
    }` });
}

/** Closes the selected page's native socket and blocks reconnect until a fresh document opens. */
export async function controlWire2Disconnect(context, endpoint) {
  await context.addInitScript((target) => {
    const connections = [];
    let offline = false;
    window.WebSocket = new Proxy(window.WebSocket, {
      construct(NativeSocket, args) {
        if (new URL(String(args[0]), location.href).href !== target) return new NativeSocket(...args);
        if (offline) throw new DOMException('The test disconnected this Wire2 device', 'NetworkError');
        const socket = new NativeSocket(...args);
        connections.push(socket);
        return socket;
      },
    });
    window.wire2CallFixture = {
      disconnect() {
        if (!connections.some((socket) => socket.readyState === WebSocket.OPEN)) throw new Error('The target has no open Wire2 socket');
        offline = true;
        for (const socket of connections) if (socket.readyState < WebSocket.CLOSING) socket.close();
      },
      closed: () => connections.every((socket) => socket.readyState === WebSocket.CLOSED),
    };
  }, endpoint);
}
