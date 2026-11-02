import CoreGraphics
import Foundation
import ImageIO
import QuartzCore

public struct MpWebmEmojiFrameSequence: Equatable {
  public let fileId: String
  public let sourceFileId: String
  public let format: String
  public let frameDurationMs: UInt64
  public let frames: [String]

  fileprivate let frameRecords: [MpWebmEmojiFrameRecord]

  static func fromJson(_ json: String) throws -> MpWebmEmojiFrameSequence {
    let object = try MpAnimationJson.object(json)
    let records = try MpWebmEmojiFrameRecord.array(object, "frames")
    let frames = records.map(\.path)
    return MpWebmEmojiFrameSequence(
      fileId: try MpAnimationJson.string(object, "file_id"),
      sourceFileId: try MpAnimationJson.string(object, "source_file_id"),
      format: (try? MpAnimationJson.string(object, "format")) ?? records.first?.format.rawValue
        ?? "png",
      frameDurationMs: UInt64(max(1, try MpAnimationJson.int(object, "frame_duration_ms"))),
      frames: frames,
      frameRecords: records
    )
  }
}

private enum MpWebmEmojiFrameFormat: String {
  case png
  case rgba8Unpremultiplied = "rgba8_unpremultiplied"
}

private struct MpWebmEmojiFrameRecord: Equatable {
  let path: String
  let format: MpWebmEmojiFrameFormat
  let width: Int?
  let height: Int?
  let byteCount: Int?

  static func array(_ object: [String: Any], _ key: String) throws -> [MpWebmEmojiFrameRecord] {
    guard let raw = object[key] as? [Any] else {
      throw MpAnimationPlayerError.missingField(key)
    }
    return try raw.enumerated().map { index, item in
      if let path = item as? String {
        return MpWebmEmojiFrameRecord(
          path: path,
          format: .png,
          width: nil,
          height: nil,
          byteCount: nil
        )
      }
      guard let frame = item as? [String: Any] else {
        throw MpAnimationPlayerError.invalidJson("invalid WebM frame record at index \(index)")
      }
      let path = try MpAnimationJson.string(frame, "path")
      let width = try MpAnimationJson.int(frame, "width")
      let height = try MpAnimationJson.int(frame, "height")
      let byteCount = try MpAnimationJson.int(frame, "byte_count")
      return MpWebmEmojiFrameRecord(
        path: path,
        format: .rgba8Unpremultiplied,
        width: width,
        height: height,
        byteCount: byteCount
      )
    }
  }
}

public struct MpMediaEngineCapabilities: Equatable {
  public let linked: Bool
  public let engine: String
  public let hasVp9Decoder: Bool
  public let reason: String?

  public var canDecodeWebmVp9: Bool {
    linked && hasVp9Decoder
  }

  public var unavailableReason: String {
    if canDecodeWebmVp9 {
      return "FFmpeg VP9 decode is available"
    }
    if let reason, !reason.isEmpty {
      return reason
    }
    if !linked {
      return "native FFmpeg media processing is not linked in this SDK build"
    }
    if !hasVp9Decoder {
      return "linked FFmpeg does not expose a VP9 decoder"
    }
    return "WebM VP9 decode is unavailable"
  }

  public static func fromJson(_ json: String) throws -> MpMediaEngineCapabilities {
    let object = try MpAnimationJson.object(json)
    return MpMediaEngineCapabilities(
      linked: MpAnimationJson.bool(object, "linked", defaultValue: false),
      engine: (try? MpAnimationJson.string(object, "engine")) ?? "unknown",
      hasVp9Decoder: MpAnimationJson.bool(object, "has_vp9_decoder", defaultValue: false),
      reason: MpAnimationJson.optionalString(object, "reason")
    )
  }
}

public final class MpWebmEmojiPlayerController {
  public var onFrame: ((CGImage, Int) -> Void)?
  public var onStatusChanged: ((String) -> Void)?

  private let decodeQueue = DispatchQueue(
    label: "co.mp.sdk.animation.webm.decode", qos: .userInitiated)
  private var frameListeners: [UUID: (CGImage, Int) -> Void] = [:]
  private var displayTicker: MpDisplayTicker?
  private var sequence: MpWebmEmojiFrameSequence?
  private var visible = false
  private var playing = false
  private var currentFrameIndex = 0
  private var accumulatedMs: UInt64 = 0
  private var lastTimestamp: CFTimeInterval = 0
  private var generation: UInt64 = 0

  public init() {}

  public var isFrameSequenceLoaded: Bool {
    guard let sequence else { return false }
    return !sequence.frameRecords.isEmpty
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

  @discardableResult
  public func loadFrameSequence(manifestJson: String, autoplay: Bool = false) throws
    -> MpWebmEmojiFrameSequence
  {
    playing = false
    displayTicker?.invalidate()
    displayTicker = nil
    sequence = nil
    currentFrameIndex = 0
    accumulatedMs = 0
    lastTimestamp = 0

    let parsed = try MpWebmEmojiFrameSequence.fromJson(manifestJson)
    guard !parsed.frames.isEmpty else {
      throw MpAnimationPlayerError.missingField("frames")
    }
    sequence = parsed
    try renderCurrentFrameOrThrow()
    onStatusChanged?(
      "Loaded WebM \(parsed.format) frame sequence: \(parsed.frameRecords.count) frames")
    if autoplay {
      play()
    }
    return parsed
  }

  @discardableResult
  public func loadFromFileManager(
    _ fileManager: FileManager,
    fileId: String,
    maxFrames: UInt32 = 120,
    fallbackFrameIntervalMs: UInt32 = 33,
    autoplay: Bool = false
  ) throws -> MpWebmEmojiFrameSequence {
    try requireWebmVp9Decoder(fileManager)
    do {
      let manifest = try fileManager.decodeCachedWebmRgbaFrameSequenceJson(
        fileId: fileId,
        maxFrames: maxFrames,
        fallbackFrameIntervalMs: fallbackFrameIntervalMs
      )
      return try loadFrameSequence(manifestJson: manifest, autoplay: autoplay)
    } catch {
      onStatusChanged?(
        "RGBA WebM frame sequence unavailable, falling back to PNG: \(error.localizedDescription)")
      let manifest = try fileManager.decodeCachedWebmFrameSequenceJson(
        fileId: fileId,
        maxFrames: maxFrames,
        fallbackFrameIntervalMs: fallbackFrameIntervalMs
      )
      return try loadFrameSequence(manifestJson: manifest, autoplay: autoplay)
    }
  }

  public func loadFromFileManagerAsync(
    _ fileManager: FileManager,
    fileId: String,
    maxFrames: UInt32 = 120,
    fallbackFrameIntervalMs: UInt32 = 33,
    autoplay: Bool = false,
    completion: @escaping (Result<MpWebmEmojiFrameSequence, Error>) -> Void
  ) {
    let generation = nextGeneration()
    resetPlaybackState()
    onStatusChanged?("Loading WebM custom emoji frames...")
    decodeQueue.async { [weak self] in
      do {
        let manifest: String
        do {
          try self?.requireWebmVp9Decoder(fileManager)
          manifest = try fileManager.decodeCachedWebmRgbaFrameSequenceJson(
            fileId: fileId,
            maxFrames: maxFrames,
            fallbackFrameIntervalMs: fallbackFrameIntervalMs
          )
        } catch {
          DispatchQueue.main.async {
            guard let self, self.generation == generation else { return }
            self.onStatusChanged?(
              "RGBA WebM frame sequence unavailable, falling back to PNG: \(error.localizedDescription)"
            )
          }
          try self?.requireWebmVp9Decoder(fileManager)
          manifest = try fileManager.decodeCachedWebmFrameSequenceJson(
            fileId: fileId,
            maxFrames: maxFrames,
            fallbackFrameIntervalMs: fallbackFrameIntervalMs
          )
        }

        let parsed = try MpWebmEmojiFrameSequence.fromJson(manifest)
        guard !parsed.frames.isEmpty else {
          throw MpAnimationPlayerError.missingField("frames")
        }
        let image = try Self.loadImage(frame: parsed.frameRecords[0], frameIndex: 0)
        DispatchQueue.main.async {
          guard let self, self.generation == generation else { return }
          self.sequence = parsed
          self.currentFrameIndex = 0
          self.accumulatedMs = 0
          self.lastTimestamp = 0
          self.notifyFrame(image, 0)
          self.onStatusChanged?(
            "Loaded WebM \(parsed.format) frame sequence: \(parsed.frameRecords.count) frames")
          if autoplay {
            self.play()
          }
          completion(.success(parsed))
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
  public func requireWebmVp9Decoder(_ fileManager: FileManager) throws
    -> MpMediaEngineCapabilities
  {
    let capabilities = try MpMediaEngineCapabilities.fromJson(fileManager.ffmpegProbeJson())
    guard capabilities.canDecodeWebmVp9 else {
      throw MpAnimationPlayerError.invalidJson(capabilities.unavailableReason)
    }
    return capabilities
  }

  public func play() {
    guard let sequence, !sequence.frameRecords.isEmpty else {
      onStatusChanged?("Load WebM frame sequence before play")
      return
    }
    playing = true
    if visible {
      ensureDisplayLink()
    }
    onStatusChanged?("Playing WebM custom emoji")
  }

  public func pause() {
    playing = false
    stopDisplayLinkIfIdle()
    onStatusChanged?("Paused WebM custom emoji")
  }

  public func stop() {
    playing = false
    currentFrameIndex = 0
    accumulatedMs = 0
    lastTimestamp = 0
    stopDisplayLinkIfIdle()
    renderCurrentFrame()
    onStatusChanged?("Stopped WebM custom emoji")
  }

  public func setVisible(_ visible: Bool) {
    self.visible = visible
    if visible && playing {
      ensureDisplayLink()
    } else {
      stopDisplayLinkIfIdle()
    }
    onStatusChanged?(visible ? "Visible" : "Hidden")
  }

  public func release() {
    _ = nextGeneration()
    displayTicker?.invalidate()
    displayTicker = nil
    sequence = nil
    playing = false
    currentFrameIndex = 0
    accumulatedMs = 0
    lastTimestamp = 0
  }

  public static func clearSharedFrameCache() {
    MpWebmEmojiFrameImageCache.shared.removeAll()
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

  private func resetPlaybackState() {
    displayTicker?.invalidate()
    displayTicker = nil
    sequence = nil
    playing = false
    currentFrameIndex = 0
    accumulatedMs = 0
    lastTimestamp = 0
  }

  private func onDisplayTick(_ tick: MpDisplayTick) {
    guard visible, playing, let sequence, !sequence.frameRecords.isEmpty else {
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
    accumulatedMs = accumulatedMs.saturatingAdd(deltaMs)

    let frameDuration = max(UInt64(1), sequence.frameDurationMs)
    var advanced = false
    while accumulatedMs >= frameDuration {
      accumulatedMs -= frameDuration
      currentFrameIndex = (currentFrameIndex + 1) % sequence.frameRecords.count
      advanced = true
    }
    if advanced {
      renderCurrentFrame()
    }
  }

  private func renderCurrentFrame() {
    do {
      try renderCurrentFrameOrThrow()
    } catch {
      onStatusChanged?("Render WebM custom emoji frame failed: \(error.localizedDescription)")
    }
  }

  private func renderCurrentFrameOrThrow() throws {
    guard let sequence, !sequence.frameRecords.isEmpty else { return }
    let index = min(currentFrameIndex, sequence.frameRecords.count - 1)
    let image = try Self.loadImage(frame: sequence.frameRecords[index], frameIndex: index)
    notifyFrame(image, index)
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

  private static func loadImage(frame: MpWebmEmojiFrameRecord, frameIndex: Int) throws
    -> CGImage
  {
    if let cached = MpWebmEmojiFrameImageCache.shared.image(for: frame.cacheKey) {
      return cached
    }

    let image: CGImage
    switch frame.format {
    case .png:
      image = try loadPngImage(path: frame.path, frameIndex: frameIndex)
    case .rgba8Unpremultiplied:
      image = try loadRgbaImage(frame: frame, frameIndex: frameIndex)
    }
    MpWebmEmojiFrameImageCache.shared.insert(image, for: frame.cacheKey)
    return image
  }

  private static func loadPngImage(path: String, frameIndex: Int) throws -> CGImage {
    let url = URL(fileURLWithPath: path)
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else {
      throw MpAnimationPlayerError.invalidJson(
        "failed to decode WebM derived PNG frame \(frameIndex): \(path)")
    }
    return image
  }

  private static func loadRgbaImage(frame: MpWebmEmojiFrameRecord, frameIndex: Int) throws
    -> CGImage
  {
    guard let width = frame.width, let height = frame.height,
      let expectedByteCount = frame.byteCount
    else {
      throw MpAnimationPlayerError.invalidJson(
        "RGBA frame \(frameIndex) is missing width, height or byte_count")
    }
    let bytes = try Data(contentsOf: URL(fileURLWithPath: frame.path))
    guard bytes.count == expectedByteCount, bytes.count == width * height * 4 else {
      throw MpAnimationPlayerError.invalidFrameBytes(
        width: width, height: height, count: bytes.count)
    }
    guard let provider = CGDataProvider(data: bytes as CFData),
      let image = CGImage(
        width: width,
        height: height,
        bitsPerComponent: 8,
        bitsPerPixel: 32,
        bytesPerRow: width * 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
        provider: provider,
        decode: nil,
        shouldInterpolate: false,
        intent: .defaultIntent
      )
    else {
      throw MpAnimationPlayerError.imageCreationFailed
    }
    return image
  }
}

extension MpWebmEmojiFrameRecord {
  fileprivate var cacheKey: String {
    "\(format.rawValue):\(path)"
  }
}

private final class MpWebmEmojiFrameImageCache {
  static let shared = MpWebmEmojiFrameImageCache()

  private let cache = NSCache<NSString, CGImage>()

  private init() {
    cache.countLimit = 240
    cache.totalCostLimit = 48 * 1024 * 1024
  }

  func image(for path: String) -> CGImage? {
    cache.object(forKey: path as NSString)
  }

  func insert(_ image: CGImage, for path: String) {
    let cost = max(1, image.bytesPerRow * image.height)
    cache.setObject(image, forKey: path as NSString, cost: cost)
  }

  func removeAll() {
    cache.removeAllObjects()
  }
}

extension UInt64 {
  fileprivate func saturatingAdd(_ rhs: UInt64) -> UInt64 {
    let (value, overflow) = addingReportingOverflow(rhs)
    return overflow ? UInt64.max : value
  }
}
