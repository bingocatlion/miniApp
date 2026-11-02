import CoreGraphics
import Foundation
import QuartzCore

public final class MpAnimationPlayerController {
  private static let renderQueueKey = DispatchSpecificKey<Void>()

  public var onFrame: ((CGImage, Int) -> Void)?
  public var onStatusChanged: ((String) -> Void)?

  private let animationManager: AnimationManager
  private let renderQueue = DispatchQueue(
    label: "co.mp.sdk.animation.render", qos: .userInitiated)
  private var frameListeners: [UUID: (CGImage, Int) -> Void] = [:]
  private var displayTicker: MpDisplayTicker?
  private var playerId: String?
  private var loadedMetadata: MpAnimationMetadata?
  private var visible = false
  private var playing = false
  private var lastTimestamp: CFTimeInterval = 0
  private var renderInFlight = false
  private var pendingDeltaMs: UInt64 = 0
  private var displayLinkAccumulatedMs: UInt64 = 0
  private var generation: UInt64 = 0

  public init(animationManager: AnimationManager = AnimationManager()) {
    self.animationManager = animationManager
    renderQueue.setSpecific(key: Self.renderQueueKey, value: ())
  }

  deinit {
    release()
  }

  @discardableResult
  public func addFrameListener(_ listener: @escaping (CGImage, Int) -> Void)
    -> MpFrameListenerToken
  {
    let id = UUID()
    frameListeners[id] = listener
    return MpFrameListenerToken { [weak self] in
      self?.frameListeners.removeValue(forKey: id)
    }
  }

  public func loadAsync(
    data: Data,
    cacheKeyHint: String? = nil,
    completion: @escaping (Result<MpAnimationMetadata, Error>) -> Void
  ) {
    let generation = nextGeneration()
    let previousPlayerId = playerId
    let initiallyVisible = visible
    displayTicker?.invalidate()
    displayTicker = nil
    playerId = nil
    loadedMetadata = nil
    playing = false
    lastTimestamp = 0
    pendingDeltaMs = 0
    displayLinkAccumulatedMs = 0
    renderInFlight = false
    let manager = animationManager
    renderQueue.async { [weak self] in
      do {
        if let previousPlayerId {
          try? manager.releasePlayer(playerId: previousPlayerId)
        }
        let metadata = try MpAnimationMetadata.fromJson(
          try manager.loadAnimationJson(data: data, cacheKeyHint: cacheKeyHint)
        )
        let options: [String: Any] = [
          "width": metadata.width,
          "height": metadata.height,
          "loop_enabled": true,
          "speed": 1.0,
          "initially_visible": initiallyVisible,
          "autoplay": false,
        ]
        let optionsData = try JSONSerialization.data(withJSONObject: options)
        let optionsJson = String(data: optionsData, encoding: .utf8)
        let player = try MpAnimationJson.object(
          try manager.createPlayerJson(assetId: metadata.assetId, optionsJson: optionsJson)
        )
        let playerId = try MpAnimationJson.string(player, "player_id")
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try manager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.playerId = playerId
          self.loadedMetadata = metadata
          self.playing = false
          self.lastTimestamp = 0
          self.pendingDeltaMs = 0
          self.displayLinkAccumulatedMs = 0
          self.renderInFlight = false
          self.notifyFrame(frame.image, frame.frameIndex)
          self.onStatusChanged?("Loaded \(metadata.format): \(metadata.frameCount) frames")
          completion(.success(metadata))
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          completion(.failure(error))
        }
      }
    }
  }

  @discardableResult
  public func load(data: Data, cacheKeyHint: String? = nil) throws -> MpAnimationMetadata {
    let generation = nextGeneration()
    let previousPlayerId = playerId
    let initiallyVisible = visible
    displayTicker?.invalidate()
    displayTicker = nil
    playerId = nil
    loadedMetadata = nil
    playing = false
    lastTimestamp = 0
    pendingDeltaMs = 0
    displayLinkAccumulatedMs = 0
    renderInFlight = false

    let result: (metadata: MpAnimationMetadata, playerId: String, frame: MpAnimationFrame) =
      try syncOnRenderQueue {
        if let previousPlayerId {
          try? animationManager.releasePlayer(playerId: previousPlayerId)
        }
        let metadata = try MpAnimationMetadata.fromJson(
          try animationManager.loadAnimationJson(data: data, cacheKeyHint: cacheKeyHint)
        )
        let options: [String: Any] = [
          "width": metadata.width,
          "height": metadata.height,
          "loop_enabled": true,
          "speed": 1.0,
          "initially_visible": initiallyVisible,
          "autoplay": false,
        ]
        let optionsData = try JSONSerialization.data(withJSONObject: options)
        let optionsJson = String(data: optionsData, encoding: .utf8)
        let player = try MpAnimationJson.object(
          try animationManager.createPlayerJson(assetId: metadata.assetId, optionsJson: optionsJson)
        )
        let playerId = try MpAnimationJson.string(player, "player_id")
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try animationManager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        return (metadata, playerId, frame)
      }
    guard self.generation == generation else {
      return result.metadata
    }
    playerId = result.playerId
    loadedMetadata = result.metadata
    onStatusChanged?("Loaded \(result.metadata.format): \(result.metadata.frameCount) frames")
    notifyFrame(result.frame.image, result.frame.frameIndex)
    return result.metadata
  }

  @discardableResult
  public func loadBundleResource(
    name: String,
    extension ext: String,
    subdirectory: String? = nil,
    bundle: Bundle = .main
  ) throws -> MpAnimationMetadata {
    guard let url = bundle.url(forResource: name, withExtension: ext, subdirectory: subdirectory)
    else {
      throw MpAnimationPlayerError.missingField("bundle resource \(name).\(ext)")
    }
    return try load(data: Data(contentsOf: url), cacheKeyHint: url.lastPathComponent)
  }

  public func play() {
    guard let playerId else {
      onStatusChanged?(
        "Play failed: \(MpAnimationPlayerError.playerNotLoaded.localizedDescription)")
      return
    }
    let manager = animationManager
    let generation = generation
    renderQueue.async { [weak self] in
      do {
        _ = try manager.play(playerId: playerId)
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try manager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.playing = true
          self.displayLinkAccumulatedMs = 0
          self.notifyFrame(frame.image, frame.frameIndex)
          self.ensureDisplayLink()
          self.onStatusChanged?("Playing")
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Play failed: \(error.localizedDescription)")
        }
      }
    }
  }

  public func pause() {
    guard let playerId else {
      onStatusChanged?(
        "Pause failed: \(MpAnimationPlayerError.playerNotLoaded.localizedDescription)")
      return
    }
    let manager = animationManager
    let generation = generation
    playing = false
    stopDisplayLinkIfIdle()
    renderQueue.async { [weak self] in
      do {
        _ = try manager.pause(playerId: playerId)
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Paused")
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Pause failed: \(error.localizedDescription)")
        }
      }
    }
  }

  public func stop() {
    guard let playerId else {
      onStatusChanged?(
        "Stop failed: \(MpAnimationPlayerError.playerNotLoaded.localizedDescription)")
      return
    }
    let manager = animationManager
    let generation = generation
    playing = false
    stopDisplayLinkIfIdle()
    renderQueue.async { [weak self] in
      do {
        _ = try manager.stop(playerId: playerId)
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try manager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.pendingDeltaMs = 0
          self.displayLinkAccumulatedMs = 0
          self.notifyFrame(frame.image, frame.frameIndex)
          self.onStatusChanged?("Stopped")
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Stop failed: \(error.localizedDescription)")
        }
      }
    }
  }

  public func seek(frameIndex: UInt32) {
    guard let playerId else {
      onStatusChanged?(
        "Seek failed: \(MpAnimationPlayerError.playerNotLoaded.localizedDescription)")
      return
    }
    let manager = animationManager
    let generation = generation
    renderQueue.async { [weak self] in
      do {
        _ = try manager.seek(playerId: playerId, frameIndex: frameIndex)
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try manager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.pendingDeltaMs = 0
          self.displayLinkAccumulatedMs = 0
          self.notifyFrame(frame.image, frame.frameIndex)
          self.onStatusChanged?("Seek \(frameIndex)")
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Seek failed: \(error.localizedDescription)")
        }
      }
    }
  }

  public func setVisible(_ visible: Bool) {
    self.visible = visible
    let manager = animationManager
    let generation = generation
    let playerId = playerId
    renderQueue.async { [weak self] in
      do {
        if let playerId {
          _ = try manager.setVisible(playerId: playerId, visible: visible)
        }
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          if visible && self.playing {
            self.ensureDisplayLink()
          } else {
            self.stopDisplayLinkIfIdle()
          }
          self.onStatusChanged?(visible ? "Visible" : "Hidden")
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Visibility failed: \(error.localizedDescription)")
        }
      }
    }
  }

  public func cacheStatsJson() throws -> String {
    try syncOnRenderQueue {
      try animationManager.cacheStatsJson()
    }
  }

  public func runtimeInfoJson() throws -> String {
    try syncOnRenderQueue {
      try animationManager.runtimeInfoJson()
    }
  }

  public func rendererBackend() throws -> String {
    let object = try MpAnimationJson.object(runtimeInfoJson())
    return (try? MpAnimationJson.string(object, "renderer_backend")) ?? "unknown"
  }

  public func clearFrameCache() {
    do {
      try syncOnRenderQueue {
        try animationManager.clearFrameCache()
      }
      onStatusChanged?("Frame cache cleared")
    } catch {
      onStatusChanged?("Clear frame cache failed: \(error.localizedDescription)")
    }
  }

  public func release() {
    displayTicker?.invalidate()
    displayTicker = nil
    releasePlayerOnly()
  }

  private func releasePlayerOnly() {
    _ = nextGeneration()
    let releasedPlayerId = playerId
    let manager = animationManager
    renderQueue.async {
      if let releasedPlayerId {
        try? manager.releasePlayer(playerId: releasedPlayerId)
      }
    }
    playerId = nil
    loadedMetadata = nil
    playing = false
    lastTimestamp = 0
    pendingDeltaMs = 0
    displayLinkAccumulatedMs = 0
    renderInFlight = false
  }

  private func requirePlayerId() throws -> String {
    guard let playerId else {
      throw MpAnimationPlayerError.playerNotLoaded
    }
    return playerId
  }

  private func ensureDisplayLink() {
    guard displayTicker == nil else { return }
    let ticker = MpDisplayTicker { [weak self] tick in
      self?.onDisplayTick(tick)
    }
    displayTicker = ticker
    ticker.start()
  }

  private func stopDisplayLinkIfIdle() {
    if !visible || !playing {
      displayTicker?.invalidate()
      displayTicker = nil
      lastTimestamp = 0
    }
  }

  private func onDisplayTick(_ tick: MpDisplayTick) {
    guard visible, playing, playerId != nil else {
      stopDisplayLinkIfIdle()
      return
    }
    let deltaMs: UInt64
    if lastTimestamp == 0 {
      deltaMs = UInt64(max(1.0, tick.duration * 1000.0))
    } else {
      deltaMs = UInt64(max(1.0, (tick.timestamp - lastTimestamp) * 1000.0))
    }
    lastTimestamp = tick.timestamp
    displayLinkAccumulatedMs = displayLinkAccumulatedMs.saturatingAdd(deltaMs)

    let frameDurationMs = targetFrameDurationMs()
    guard displayLinkAccumulatedMs >= frameDurationMs else {
      return
    }
    let tickDeltaMs = displayLinkAccumulatedMs
    displayLinkAccumulatedMs = 0
    scheduleTick(deltaMs: tickDeltaMs)
  }

  private func scheduleTick(deltaMs: UInt64) {
    pendingDeltaMs = pendingDeltaMs.saturatingAdd(deltaMs)
    guard !renderInFlight else {
      return
    }
    renderInFlight = true
    let accumulatedDeltaMs = pendingDeltaMs
    pendingDeltaMs = 0
    let manager = animationManager
    let generation = generation
    renderQueue.async { [weak self] in
      do {
        let frames = try MpAnimationJson.objectArray(
          try manager.tickVisiblePlayersJson(deltaMs: accumulatedDeltaMs)
        )
        let frame = try frames.first.map { try Self.makeFrame($0) }
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          if let frame {
            self.notifyFrame(frame.image, frame.frameIndex)
          }
          self.finishRenderPass()
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.finishRenderPass()
          self.onStatusChanged?("Tick failed: \(error.localizedDescription)")
        }
      }
    }
  }

  private func renderCurrentFrameAsync() {
    guard let playerId else { return }
    let manager = animationManager
    let generation = generation
    renderQueue.async { [weak self] in
      do {
        let frame = try Self.makeFrame(
          try MpAnimationJson.object(
            try manager.renderCurrentFrameJson(playerId: playerId)
          )
        )
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.notifyFrame(frame.image, frame.frameIndex)
        }
      } catch {
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.onStatusChanged?("Render failed: \(error.localizedDescription)")
        }
      }
    }
  }

  private func finishRenderPass() {
    renderInFlight = false
    if pendingDeltaMs > 0, visible, playing {
      scheduleTick(deltaMs: 0)
    }
  }

  private func renderCurrentFrame() throws {
    let playerId = try requirePlayerId()
    let frame = try syncOnRenderQueue {
      try Self.makeFrame(
        try MpAnimationJson.object(
          try animationManager.renderCurrentFrameJson(playerId: playerId)
        )
      )
    }
    notifyFrame(frame.image, frame.frameIndex)
  }

  private func targetFrameDurationMs() -> UInt64 {
    guard let frameRate = loadedMetadata?.frameRate, frameRate > 0 else {
      return 16
    }
    return UInt64(max(1.0, (1000.0 / frameRate).rounded()))
  }

  private func notifyFrame(_ image: CGImage, _ frameIndex: Int) {
    onFrame?(image, frameIndex)
    for listener in frameListeners.values {
      listener(image, frameIndex)
    }
  }

  private func nextGeneration() -> UInt64 {
    generation = generation.saturatingAdd(1)
    return generation
  }

  private func syncOnRenderQueue<T>(_ work: () throws -> T) throws -> T {
    if DispatchQueue.getSpecific(key: Self.renderQueueKey) != nil {
      return try work()
    }
    return try renderQueue.sync(execute: work)
  }

  private static func makeFrame(_ object: [String: Any]) throws -> MpAnimationFrame {
    let width = try MpAnimationJson.int(object, "width")
    let height = try MpAnimationJson.int(object, "height")
    let frameIndex = try MpAnimationJson.int(object, "frame_index")
    let bytes = try MpAnimationJson.bytes(object, "bytes")
    guard bytes.count == width * height * 4 else {
      throw MpAnimationPlayerError.invalidFrameBytes(
        width: width, height: height, count: bytes.count)
    }

    var mutableBytes = bytes
    guard let provider = CGDataProvider(data: Data(mutableBytes) as CFData),
      let image = CGImage(
        width: width,
        height: height,
        bitsPerComponent: 8,
        bitsPerPixel: 32,
        bytesPerRow: width * 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
        provider: provider,
        decode: nil,
        shouldInterpolate: false,
        intent: .defaultIntent
      )
    else {
      throw MpAnimationPlayerError.imageCreationFailed
    }
    mutableBytes.removeAll(keepingCapacity: false)
    return MpAnimationFrame(image: image, frameIndex: frameIndex)
  }
}

extension UInt64 {
  fileprivate func saturatingAdd(_ value: UInt64) -> UInt64 {
    let (result, overflow) = addingReportingOverflow(value)
    return overflow ? UInt64.max : result
  }
}
