#if os(iOS) || os(macOS) || os(tvOS)
import CoreImage
import Foundation
import ImageIO

/// Samples the SDK's prepared WebM PNG frames on the application composition clock.
final class IOSWebMCompositionFrames {
    private let frames: [(atUs: Int64, url: URL)]
    private let durationUs: Int64
    private let sourceStartMs: Int64
    private let loops: Bool
    private let lock = NSLock()
    private var cached: (index: Int, image: CIImage)?

    /// Validates the monotonic timeline and confines frame URLs to SDK staging.
    init(input: URL, manifest: Any?, sourceStartMs: Int64, loops: Bool) throws {
        guard let manifest = manifest as? [String: Any],
              let duration = manifest["duration_us"] as? Int64, duration > 0,
              let records = manifest["frames"] as? [[String: Any]], !records.isEmpty else {
            throw IOSAppVideoComposition.unsupported()
        }
        let directory = input.deletingLastPathComponent().resolvingSymlinksInPath().path + "/"
        var previous: Int64 = -1
        frames = try records.map { record in
            guard let time = record["at_us"] as? Int64, time > previous, time < duration,
                  let path = record["local_path"] as? String, path.hasPrefix("/") else {
                throw IOSAppVideoComposition.unsupported()
            }
            let url = URL(fileURLWithPath: path).resolvingSymlinksInPath()
            guard url.path.hasPrefix(directory), url.pathExtension == "png" else {
                throw IOSAppVideoComposition.unsupported()
            }
            previous = time
            return (time, url)
        }
        guard frames.first?.atUs == 0 else { throw IOSAppVideoComposition.unsupported() }
        durationUs = duration
        self.sourceStartMs = sourceStartMs
        self.loops = loops
    }

    /// Reads the last frame at or before the trimmed source time, retaining one bitmap.
    func image(at localMs: Double) throws -> CIImage? {
        let elapsed = (Double(sourceStartMs) + localMs) * 1_000
        let duration = Double(durationUs)
        guard loops || elapsed < duration else { return nil }
        let position = loops ? elapsed.truncatingRemainder(dividingBy: duration) : elapsed
        var lower = 0
        var upper = frames.count
        while lower + 1 < upper {
            let middle = lower + (upper - lower) / 2
            if Double(frames[middle].atUs) <= position {
                lower = middle
            } else {
                upper = middle
            }
        }
        lock.lock()
        defer { lock.unlock() }
        if let cached, cached.index == lower { return cached.image }
        guard let source = CGImageSourceCreateWithURL(frames[lower].url as CFURL, nil),
              let decoded = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            throw IOSAppVideoComposition.unsupported()
        }
        let image = CIImage(cgImage: decoded)
        cached = (lower, image)
        return image
    }
}
#endif
