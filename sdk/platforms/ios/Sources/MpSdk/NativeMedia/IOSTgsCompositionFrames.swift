#if os(iOS) || os(macOS) || os(tvOS)
import CoreImage
import Foundation
import Lottie
import QuartzCore
import zlib

/// Samples a TGS vector off screen and returns immutable, transparent frames for the compositor.
final class IOSTgsCompositionFrames {
    private static let maximumJSONBytes = 8 * 1_024 * 1_024
    private let lock = NSLock()
    private let layer: LottieAnimationLayer
    private let bitmap: CGContext
    private let bounds: CGRect
    private let firstFrame: Double
    private let frameRate: Double
    private let durationMs: Double
    private let sourceStartMs: Int64
    private let loops: Bool
    private var cached: (frame: Double, image: CIImage)?

    /// Opens SDK-staged gzip JSON and creates a display-independent layer at the output track size.
    init(url: URL, pixelSize: CGSize, sourceStartMs: Int64, loops: Bool) throws {
        let data = try Self.inflateSource(at: url)
        guard let metadata = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let first = metadata["ip"] as? Double, first.isFinite,
              let end = metadata["op"] as? Double, end > first,
              let rate = metadata["fr"] as? Double, rate.isFinite, rate > 0,
              (metadata["assets"] as? [[String: Any]] ?? []).allSatisfy({ $0["p"] == nil }),
              let animation = try? LottieAnimation.from(data: data),
              animation.bounds.width > 0, animation.bounds.height > 0 else {
            throw IOSAppVideoComposition.unsupported()
        }
        durationMs = (end - first) / rate * 1_000
        let width = max(1, Int(pixelSize.width.rounded()))
        let height = max(1, Int(pixelSize.height.rounded()))
        guard durationMs.isFinite, durationMs > 0,
              width <= 8_192, height <= 8_192, width * height <= 24_000_000,
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
            throw IOSAppVideoComposition.unsupported()
        }
        firstFrame = first
        frameRate = rate
        self.sourceStartMs = sourceStartMs
        self.loops = loops
        bitmap = context
        bounds = animation.bounds
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer = LottieAnimationLayer(animation: animation, configuration: LottieConfiguration(renderingEngine: .mainThread))
        layer.animationLayer?.frame = animation.bounds
        CATransaction.commit()
    }

    /// Wraps the source clock for looping tracks and renders each source frame only when it changes.
    func image(at localMs: Double) throws -> CIImage? {
        let elapsed = Double(sourceStartMs) + localMs
        guard loops || elapsed < durationMs else { return nil }
        let position = loops ? elapsed.truncatingRemainder(dividingBy: durationMs) : elapsed
        let frame = firstFrame + floor(position * frameRate / 1_000)
        lock.lock()
        defer { lock.unlock() }
        if let cached, cached.frame == frame { return cached.image }

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        layer.currentFrame = CGFloat(frame)
        layer.forceDisplayUpdate()
        let width = CGFloat(bitmap.width)
        let height = CGFloat(bitmap.height)
        bitmap.clear(CGRect(x: 0, y: 0, width: width, height: height))
        bitmap.saveGState()
        bitmap.translateBy(x: 0, y: height)
        bitmap.scaleBy(x: width / bounds.width, y: -height / bounds.height)
        layer.render(in: bitmap)
        bitmap.restoreGState()
        guard let rendered = bitmap.makeImage() else { throw IOSAppVideoComposition.unsupported() }
        let image = CIImage(cgImage: rendered)
        cached = (frame, image)
        return image
    }

    /// Inflates staged gzip bytes without exceeding the SDK's native animation payload bound.
    private static func inflateSource(at url: URL) throws -> Data {
        guard let stream = InputStream(url: url) else { throw IOSAppVideoComposition.unsupported() }
        stream.open()
        defer { stream.close() }
        var inflater = z_stream()
        guard inflateInit2_(&inflater, MAX_WBITS + 16, zlibVersion(), Int32(MemoryLayout<z_stream>.size)) == Z_OK else {
            throw IOSAppVideoComposition.unsupported()
        }
        defer { inflateEnd(&inflater) }

        var input = [UInt8](repeating: 0, count: 16_384)
        var buffer = [UInt8](repeating: 0, count: 16_384)
        let capacity = buffer.count
        var result = Data()
        while true {
            let count = stream.read(&input, maxLength: input.count)
            guard count > 0 else { throw IOSAppVideoComposition.unsupported() }
            let complete = try input.withUnsafeMutableBufferPointer { bytes in
                inflater.next_in = bytes.baseAddress
                inflater.avail_in = UInt32(count)
                repeat {
                    let status = buffer.withUnsafeMutableBufferPointer { destination in
                        inflater.next_out = destination.baseAddress
                        inflater.avail_out = UInt32(capacity)
                        return inflate(&inflater, Z_NO_FLUSH)
                    }
                    let produced = capacity - Int(inflater.avail_out)
                    guard produced <= maximumJSONBytes - result.count else {
                        throw IOSAppVideoComposition.unsupported()
                    }
                    result.append(contentsOf: buffer.prefix(produced))
                    if status == Z_STREAM_END { return true }
                    if status == Z_BUF_ERROR, inflater.avail_in == 0 { return false }
                    guard status == Z_OK else { throw IOSAppVideoComposition.unsupported() }
                } while inflater.avail_in > 0 || inflater.avail_out == 0
                return false
            }
            if complete { return result }
        }
    }
}
#endif
