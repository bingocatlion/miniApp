#if os(iOS) || os(macOS) || os(tvOS)
import CoreImage
import Foundation
import ImageIO
import os.log

/// Decodes and orders the visual tracks for an application video export.
struct IOSImageCompositionLayers {
    private static let log = OSLog(subsystem: "co.mp.sdk", category: "composition")
    private let tracks: [ImageTrack]

    /// Prepares images once and breaks z-order ties by their original position in the request.
    init(_ entries: [[String: Any]], durationMs: Int64, canvas: CGSize) throws {
        os_log("Preparing %ld overlay tracks for a %lld ms export", log: Self.log, type: .debug, entries.count, durationMs)
        tracks = try entries.enumerated().map { index, entry in
            (index: index, track: try ImageTrack(entry, durationMs: durationMs, canvas: canvas))
        }.sorted { ($0.track.zIndex, $0.index) < ($1.track.zIndex, $1.index) }.map(\.track)
        os_log("Prepared %ld overlay tracks", log: Self.log, type: .debug, tracks.count)
    }

    /// Composites the active images over the base frame, from back to front.
    func render(at timeMs: Double, over frame: CIImage, canvas: CGSize) throws -> CIImage {
        try tracks.reduce(frame) { result, track in
            try track.render(at: timeMs, canvas: canvas)?.composited(over: result) ?? result
        }
    }

    /// Holds one visual source, its display range, and all time-varying transforms.
    private struct ImageTrack {
        let imageAt: (Double) throws -> CIImage?
        let zIndex: Int64
        let range: Range<Int64>
        let size: CGSize
        let anchor: CGPoint
        let base: Pose
        let keyframes: [Keyframe]

        /// Validates geometry and prepares a still or timed visual from SDK staging.
        init(_ track: [String: Any], durationMs: Int64, canvas: CGSize) throws {
            let time = track["time"] as? [String: Any] ?? [:]
            let start = time["start_ms"] as? Int64 ?? 0
            let sourceStartMs = time["source_start_ms"] as? Int64 ?? 0
            guard start >= 0, start < durationMs, sourceStartMs >= 0,
                  let transform = track["transform"] as? [String: Any],
                  (transform["coordinate_space"] as? String ?? "normalized") == "normalized",
                  let dimensions = transform["size"] as? [String: Any],
                  let width = dimensions["width"] as? Double, width > 0, width <= 1,
                  let height = dimensions["height"] as? Double, height > 0, height <= 1,
                  let anchor = point(transform["anchor"] ?? ["x": 0.5, "y": 0.5]),
                  let url = IOSAppVideoComposition.sourceURL(track) else {
                throw IOSAppVideoComposition.unsupported()
            }
            let remaining = durationMs - start
            let duration = min(time["duration_ms"] as? Int64 ?? remaining, remaining)
            guard duration > 0 else { throw IOSAppVideoComposition.unsupported() }
            let kind = track["kind"] as? String
            let render = track["render"] as? [String: Any] ?? [:]
            if kind == "tgs" || kind == "webm" {
                let background = (render["background"] as? String ?? "")
                    .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard background.isEmpty || background == "transparent" else { throw IOSAppVideoComposition.unsupported() }
            }
            let loops = render["loop"] as? Bool ?? true
            if kind == "tgs" {
                let frames = try IOSTgsCompositionFrames(url: url,
                    pixelSize: CGSize(width: width * canvas.width, height: height * canvas.height),
                    sourceStartMs: sourceStartMs, loops: loops)
                imageAt = frames.image(at:)
            } else if kind == "webm" {
                let source = track["source"] as? [String: Any]
                let frames = try IOSWebMCompositionFrames(input: url, manifest: source?["webm_frames"],
                    sourceStartMs: sourceStartMs, loops: loops)
                imageAt = frames.image(at:)
            } else {
                guard let source = CGImageSourceCreateWithURL(url as CFURL, nil), CGImageSourceGetCount(source) == 1,
                      let bitmap = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
                    throw IOSAppVideoComposition.unsupported()
                }
                let image = CIImage(cgImage: bitmap)
                imageAt = { _ in image }
            }
            zIndex = transform["z_index"] as? Int64 ?? 0
            range = start..<(start + duration)
            size = CGSize(width: width, height: height)
            self.anchor = anchor
            base = try Pose(transform, fallback: nil)
            keyframes = try Keyframe.parse(track["keyframes"], base: base)
        }

        /// Samples the track clock and places the decoded image in Core Image's bottom-left coordinates.
        func render(at timeMs: Double, canvas: CGSize) throws -> CIImage? {
            guard timeMs >= Double(range.lowerBound), timeMs < Double(range.upperBound) else { return nil }
            let localMs = timeMs - Double(range.lowerBound)
            let pose = sample(localMs)
            guard pose.opacity > 0, let image = try imageAt(localMs) else { return nil }
            let width = size.width * canvas.width * pose.scale
            let height = size.height * canvas.height * pose.scale
            let transform = CGAffineTransform(scaleX: width / image.extent.width, y: height / image.extent.height)
                .concatenating(CGAffineTransform(translationX: -anchor.x * width, y: -(1 - anchor.y) * height))
                .concatenating(CGAffineTransform(rotationAngle: pose.rotation))
                .concatenating(CGAffineTransform(translationX: pose.center.x * canvas.width,
                                                 y: (1 - pose.center.y) * canvas.height))
            let positioned = image.transformed(by: transform)
            if pose.opacity == 1 { return positioned }
            return positioned.applyingFilter("CIColorMatrix", parameters: [
                "inputAVector": CIVector(x: 0, y: 0, z: 0, w: pose.opacity),
            ])
        }

        /// Uses the left keyframe's interpolation and holds the first and last poses at the edges.
        private func sample(_ localMs: Double) -> Pose {
            guard let first = keyframes.first else { return base }
            if localMs <= Double(first.atMs) { return first.pose }
            for (left, right) in zip(keyframes, keyframes.dropFirst()) where localMs <= Double(right.atMs) {
                if left.hold { return left.pose }
                let fraction = (localMs - Double(left.atMs)) / Double(right.atMs - left.atMs)
                return left.pose.interpolate(to: right.pose, fraction: fraction)
            }
            return keyframes.last?.pose ?? first.pose
        }
    }

    /// Reads a normalized top-left point shared by the anchor and poses.
    private static func point(_ value: Any) -> CGPoint? {
        guard let fields = value as? [String: Any],
              let x = fields["x"] as? Double, (0...1).contains(x),
              let y = fields["y"] as? Double, (0...1).contains(y) else { return nil }
        return CGPoint(x: x, y: y)
    }

    /// Holds the animatable values of the base transform or a resolved keyframe.
    private struct Pose {
        let center: CGPoint
        let scale: Double
        let rotation: Double
        let opacity: Double

        /// Resolves omitted keyframe fields against the base transform.
        init(_ values: [String: Any], fallback: Pose?) throws {
            let center = values["center"].map { point($0) } ?? fallback?.center
            let scale = values["scale"] as? Double ?? fallback?.scale ?? 1
            let rotation = (values["rotation_deg"] as? Double).map { -$0 / 180 * .pi } ?? fallback?.rotation ?? 0
            let opacity = values["opacity"] as? Double ?? fallback?.opacity ?? 1
            guard let center, (0...16).contains(scale), scale > 0, rotation.isFinite, (0...1).contains(opacity) else {
                throw IOSAppVideoComposition.unsupported()
            }
            self.init(center: center, scale: scale, rotation: rotation, opacity: opacity)
        }

        /// Stores normalized geometric values and an angle in radians.
        private init(center: CGPoint, scale: Double, rotation: Double, opacity: Double) {
            self.center = center
            self.scale = scale
            self.rotation = rotation
            self.opacity = opacity
        }

        /// Linearly interpolates each scalar, including the rotation angle itself.
        func interpolate(to other: Pose, fraction: Double) -> Pose {
            func lerp(_ from: Double, _ to: Double) -> Double { (1 - fraction) * from + fraction * to }
            return Pose(center: CGPoint(x: lerp(center.x, other.center.x), y: lerp(center.y, other.center.y)),
                        scale: lerp(scale, other.scale), rotation: lerp(rotation, other.rotation),
                        opacity: lerp(opacity, other.opacity))
        }
    }

    /// Marks a pose and the interpolation to use until its successor.
    private struct Keyframe {
        let atMs: Int64
        let pose: Pose
        let hold: Bool

        /// Parses strictly increasing track-local times and resolves the poses once before export.
        static func parse(_ value: Any?, base: Pose) throws -> [Keyframe] {
            guard let value else { return [] }
            guard let entries = value as? [[String: Any]] else { throw IOSAppVideoComposition.unsupported() }
            var poses: [Keyframe] = []
            for entry in entries {
                let interpolation = (entry["interpolation"] as? String ?? "")
                    .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard let time = (entry["at_ms"] ?? entry["time_ms"]) as? Int64,
                      time > (poses.last?.atMs ?? -1), ["", "linear", "hold"].contains(interpolation) else {
                    throw IOSAppVideoComposition.unsupported()
                }
                poses.append(Keyframe(atMs: time, pose: try Pose(entry, fallback: base), hold: interpolation == "hold"))
            }
            return poses
        }
    }
}
#endif
