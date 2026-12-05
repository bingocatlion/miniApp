#if os(iOS) || os(macOS) || os(tvOS)
import AVFoundation
import CoreImage
import CoreVideo
import Foundation

/// Carries an export's immutable layer plan and base-track placement into AVFoundation's frame requests.
final class IOSImageVideoInstruction: NSObject, AVVideoCompositionInstructionProtocol, @unchecked Sendable {
    let timeRange: CMTimeRange
    let baseTrackID: CMPersistentTrackID
    let fit: CGAffineTransform
    let layers: IOSImageCompositionLayers
    let enablePostProcessing = false
    let containsTweening = true
    let passthroughTrackID = kCMPersistentTrackID_Invalid
    let requiredSourceTrackIDs: [NSValue]?

    /// Requires AVFoundation to decode the base track for each output frame in the edit range.
    init(timeRange: CMTimeRange, baseTrackID: CMPersistentTrackID, fit: CGAffineTransform,
         layers: IOSImageCompositionLayers) {
        self.timeRange = timeRange
        self.baseTrackID = baseTrackID
        self.fit = fit
        self.layers = layers
        requiredSourceTrackIDs = [NSNumber(value: baseTrackID)]
    }
}

/// Composites each decoded frame synchronously with a thread-safe Core Image context.
final class IOSImageVideoCompositor: NSObject, AVVideoCompositing, @unchecked Sendable {
    private static let pixelFormat = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
    private static let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
    private let context = CIContext(options: [.cacheIntermediates: false, .workingColorSpace: colorSpace])

    var sourcePixelBufferAttributes: [String: Any]? { Self.pixelFormat }
    var requiredPixelBufferAttributesForRenderContext: [String: Any] { Self.pixelFormat }

    /// Frame requests carry the current render context, so there is no shared context state to update.
    func renderContextChanged(_ newRenderContext: AVVideoCompositionRenderContext) {}

    /// Composes one frame into the output pool and finishes the request before returning.
    func startRequest(_ request: AVAsynchronousVideoCompositionRequest) {
        guard let instruction = request.videoCompositionInstruction as? IOSImageVideoInstruction,
              let buffer = request.sourceFrame(byTrackID: instruction.baseTrackID),
              let destination = request.renderContext.newPixelBuffer() else {
            request.finish(with: IOSAppVideoComposition.unsupported())
            return
        }
        let canvas = request.renderContext.size
        let bounds = CGRect(origin: .zero, size: canvas)
        let source = CIImage(cvPixelBuffer: buffer)
        // The fitted base transform uses AVFoundation's top-left coordinates.
        let sourceFlip = CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: 0, ty: source.extent.height)
        let canvasFlip = CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: 0, ty: canvas.height)
        let base = source.transformed(by: sourceFlip.concatenating(instruction.fit).concatenating(canvasFlip))
            .composited(over: CIImage(color: CIColor(red: 0, green: 0, blue: 0)).cropped(to: bounds))
        let milliseconds = CMTimeGetSeconds(request.compositionTime) * 1_000
        do {
            let result = try instruction.layers.render(at: milliseconds, over: base, canvas: canvas)
            context.render(result, to: destination, bounds: bounds, colorSpace: Self.colorSpace)
            request.finish(withComposedVideoFrame: destination)
        } catch {
            request.finish(with: error)
        }
    }
}
#endif
