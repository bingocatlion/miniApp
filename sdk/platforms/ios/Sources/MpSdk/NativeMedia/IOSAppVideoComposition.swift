#if os(iOS) || os(macOS) || os(tvOS)
import AudioToolbox
import AVFoundation
import Foundation

/// Prepares an AVFoundation composition using the app task's private source and exact output canvas.
struct IOSAppVideoComposition {
    private let asset: AVMutableComposition
    private let video: AVMutableVideoComposition
    private let audioMix: AVMutableAudioMix?

    /// Validates the supported timeline before creating the video and audio edit ranges.
    init(request: [String: Any]) throws {
        guard let timeline = request["timeline"] as? [String: Any],
              let durationMs = timeline["duration_ms"] as? Int64, durationMs > 0,
              let tracks = timeline["tracks"] as? [[String: Any]],
              let output = request["output"] as? [String: Any],
              let resolution = output["resolution"] as? [String: Any],
              let width = resolution["width"] as? Int32, width > 0,
              let height = resolution["height"] as? Int32, height > 0 else {
            throw Self.unsupported()
        }
        let baseTracks = tracks.filter { $0["kind"] as? String == "video" }
        let audioTracks = tracks.filter { $0["kind"] as? String == "audio" }
        let overlays = tracks.filter { ["image", "tgs", "webm"].contains($0["kind"] as? String ?? "") }
        guard baseTracks.count == 1, tracks.count == 1 + audioTracks.count + overlays.count,
              let track = baseTracks.first,
              Self.usesDefaultTransform(track["transform"]), let input = Self.sourceURL(track) else {
            throw Self.unsupported()
        }

        let appOutputFields = ["container", "video_codec", "audio_codec", "audio_mix_policy",
                               "orientation_policy", "resolution", "fps", "quality"]
        let audioCodec = (output["audio_codec"] as? String ?? "aac").lowercased()
        let audioPolicy = output["audio_mix_policy"] as? String ?? "replace"
        guard Set(output.keys).isSubset(of: appOutputFields),
              (output["container"] as? String ?? "mp4").lowercased() == "mp4",
              (output["video_codec"] as? String ?? "h264").lowercased() == "h264",
              ["aac", "none"].contains(audioCodec), ["none", "keep_original", "replace", "mix"].contains(audioPolicy),
              (output["orientation_policy"] as? String ?? "bake") == "bake",
              (output["quality"] as? String ?? "high") == "high" else {
            throw Self.unsupported()
        }

        let time = track["time"] as? [String: Any] ?? [:]
        let sourceStartMs = time["source_start_ms"] as? Int64 ?? 0
        guard sourceStartMs >= 0, sourceStartMs <= Int64.max - durationMs,
              (time["start_ms"] as? Int64 ?? 0) == 0,
              (time["duration_ms"] as? Int64 ?? durationMs) == durationMs else {
            throw Self.unsupported()
        }
        let clip = CMTimeRange(start: CMTime(value: sourceStartMs, timescale: 1000),
                               duration: CMTime(value: durationMs, timescale: 1000))
        let original = Self.openAsset(input)
        let assembly = AVMutableComposition()
        let videos = original.tracks(withMediaType: .video)
        guard videos.count == 1, let sourceVideo = videos.first,
              CMTimeRangeContainsTimeRange(sourceVideo.timeRange, otherRange: clip),
              let videoTrack = assembly.addMutableTrack(withMediaType: .video,
                                                        preferredTrackID: kCMPersistentTrackID_Invalid) else {
            throw Self.unsupported()
        }
        try videoTrack.insertTimeRange(clip, of: sourceVideo, at: .zero)
        if audioCodec == "aac", audioPolicy != "none" {
            audioMix = try Self.prepareAudio(from: original, clip: clip, external: audioTracks,
                                             policy: audioPolicy, into: assembly)
        } else {
            audioMix = nil
        }

        let frame: CMTime
        if let fps = output["fps"] as? Int32 {
            guard (1...240).contains(fps) else { throw Self.unsupported() }
            frame = CMTime(value: 1, timescale: fps)
        } else {
            let sourceFrame = sourceVideo.minFrameDuration
            frame = sourceFrame.isNumeric && sourceFrame > .zero ? sourceFrame : CMTime(value: 1, timescale: 30)
        }
        let canvas = CGSize(width: Int(width), height: Int(height))
        let layers = overlays.isEmpty ? nil : try IOSImageCompositionLayers(overlays, durationMs: durationMs, canvas: canvas)
        video = try Self.fitVideo(sourceVideo, track: videoTrack, duration: clip.duration, frame: frame,
                                  canvas: canvas, layers: layers)
        asset = assembly
    }

    /// Creates an H.264 export that renders the requested edit and contains at most one AAC track.
    func export(to path: URL) throws -> AVAssetExportSession {
        guard let session = AVAssetExportSession(asset: asset, presetName: AVAssetExportPresetHighestQuality),
              session.supportedFileTypes.contains(.mp4) else {
            throw Self.unsupported()
        }
        session.outputURL = path
        session.outputFileType = .mp4
        session.videoComposition = video
        session.audioMix = audioMix
        return session
    }

    /// Reopens the completed file and checks timing, canvas dimensions and actual track codecs.
    func verify(_ path: URL) throws {
        let result = AVURLAsset(url: path, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
        let videos = result.tracks(withMediaType: .video)
        let audio = result.tracks(withMediaType: .audio)
        let audioTypes: Set<FourCharCode> = [kAudioFormatMPEG4AAC, kAudioFormatMPEG4AAC_HE, kAudioFormatMPEG4AAC_HE_V2]
        guard videos.count == 1, let encodedVideo = videos.first,
              let descriptions = encodedVideo.formatDescriptions as? [CMFormatDescription],
              !descriptions.isEmpty, audio.count == (audioMix == nil ? 0 : 1),
              abs(CMTimeGetSeconds(encodedVideo.timeRange.duration - asset.duration)) <= CMTimeGetSeconds(video.frameDuration),
              abs(CMTimeGetSeconds(result.duration - asset.duration)) <= CMTimeGetSeconds(video.frameDuration),
              descriptions.allSatisfy({ description in
                  let dimensions = CMVideoFormatDescriptionGetDimensions(description)
                  return CMFormatDescriptionGetMediaSubType(description) == kCMVideoCodecType_H264
                      && CGFloat(dimensions.width) == video.renderSize.width
                      && CGFloat(dimensions.height) == video.renderSize.height
              }), audio.allSatisfy({ track in
                  guard let formats = track.formatDescriptions as? [CMFormatDescription], !formats.isEmpty
                  else { return false }
                  return formats.allSatisfy { audioTypes.contains(CMFormatDescriptionGetMediaSubType($0)) }
              }) else {
            throw Self.unsupported()
        }
    }

    /// Composes original and external audio according to the timeline's policy.
    private static func prepareAudio(
        from source: AVAsset, clip: CMTimeRange, external: [[String: Any]], policy: String,
        into assembly: AVMutableComposition
    ) throws -> AVMutableAudioMix? {
        var inputs: [AVAudioMixInputParameters] = []
        if policy != "replace" || external.isEmpty {
            let tracks = source.tracks(withMediaType: .audio)
            guard tracks.count <= 1 else { throw unsupported() }
            if let original = tracks.first {
                let audible = CMTimeRangeGetIntersection(original.timeRange, otherRange: clip)
                if audible.isValid, !audible.isEmpty {
                    let target = try addAudio(original, sourceRange: audible, at: audible.start - clip.start,
                                              into: assembly)
                    inputs.append(AVMutableAudioMixInputParameters(track: target))
                }
            }
        }
        if policy != "keep_original" {
            guard policy != "replace" || external.count <= 1 else { throw unsupported() }
            inputs += try external.map { try addExternalAudio($0, videoDuration: clip.duration, into: assembly) }
        }
        guard !inputs.isEmpty else { return nil }
        let mix = AVMutableAudioMix()
        mix.inputParameters = inputs
        return mix
    }

    /// Places one trimmed external sound and sets its volume and fades on the output timeline.
    private static func addExternalAudio(
        _ track: [String: Any], videoDuration: CMTime, into assembly: AVMutableComposition
    ) throws -> AVAudioMixInputParameters {
        guard let path = sourceURL(track) else { throw unsupported() }
        let asset = openAsset(path)
        let tracks = asset.tracks(withMediaType: .audio)
        guard tracks.count == 1, let source = tracks.first else { throw unsupported() }
        let time = track["time"] as? [String: Any] ?? [:]
        let start = CMTime(value: time["start_ms"] as? Int64 ?? 0, timescale: 1000)
        let sourceStart = CMTime(value: time["source_start_ms"] as? Int64 ?? 0, timescale: 1000)
        let available = min(videoDuration - start, CMTimeRangeGetEnd(source.timeRange) - sourceStart)
        let duration = time["duration_ms"].flatMap { $0 as? Int64 }
            .map { min(CMTime(value: $0, timescale: 1000), available) } ?? available
        guard start >= .zero, sourceStart >= source.timeRange.start, duration.isNumeric, duration > .zero else {
            throw unsupported()
        }

        let mix = track["mix"] as? [String: Any] ?? [:]
        let volume = Float((mix["volume"] ?? track["volume"]) as? Double ?? 1)
        let fadeIn = CMTime(value: (mix["fade_in_ms"] ?? track["fade_in_ms"]) as? Int64 ?? 0, timescale: 1000)
        let fadeOut = CMTime(value: (mix["fade_out_ms"] ?? track["fade_out_ms"]) as? Int64 ?? 0, timescale: 1000)
        guard (0...4).contains(volume), fadeIn >= .zero, fadeOut >= .zero, fadeIn + fadeOut <= duration else {
            throw unsupported()
        }

        let target = try addAudio(source, sourceRange: CMTimeRange(start: sourceStart, duration: duration),
                                  at: start, into: assembly)
        let input = AVMutableAudioMixInputParameters(track: target)
        if fadeIn > .zero {
            input.setVolumeRamp(fromStartVolume: 0, toEndVolume: volume,
                                timeRange: CMTimeRange(start: start, duration: fadeIn))
        } else {
            input.setVolume(volume, at: start)
        }
        if fadeOut > .zero {
            input.setVolumeRamp(fromStartVolume: volume, toEndVolume: 0,
                                timeRange: CMTimeRange(start: start + duration - fadeOut, duration: fadeOut))
        }
        return input
    }

    /// Inserts a readable track range while retaining the media origin through its assembly segment.
    private static func addAudio(
        _ source: AVAssetTrack, sourceRange: CMTimeRange, at position: CMTime, into assembly: AVMutableComposition
    ) throws -> AVMutableCompositionTrack {
        guard let target = assembly.addMutableTrack(withMediaType: .audio,
                                                    preferredTrackID: kCMPersistentTrackID_Invalid) else {
            throw unsupported()
        }
        try target.insertTimeRange(sourceRange, of: source, at: position)
        return target
    }

    /// Bakes the input's display orientation and fits the image inside the output without stretching it.
    private static func fitVideo(
        _ source: AVAssetTrack, track: AVCompositionTrack, duration: CMTime, frame: CMTime, canvas: CGSize,
        layers: IOSImageCompositionLayers?
    ) throws -> AVMutableVideoComposition {
        let display = source.preferredTransform
        let bounds = CGRect(origin: .zero, size: source.naturalSize).applying(display).standardized
        guard bounds.width.isFinite, bounds.height.isFinite, bounds.width > 0, bounds.height > 0 else {
            throw unsupported()
        }
        let scale = min(canvas.width / bounds.width, canvas.height / bounds.height)
        let fit = display
            .concatenating(CGAffineTransform(translationX: -bounds.minX, y: -bounds.minY))
            .concatenating(CGAffineTransform(scaleX: scale, y: scale))
            .concatenating(CGAffineTransform(translationX: (canvas.width - bounds.width * scale) / 2,
                                             y: (canvas.height - bounds.height * scale) / 2))
        let result = AVMutableVideoComposition()
        result.renderSize = canvas
        result.frameDuration = frame
        let range = CMTimeRange(start: .zero, duration: duration)
        if let layers {
            result.customVideoCompositorClass = IOSImageVideoCompositor.self
            result.instructions = [IOSImageVideoInstruction(timeRange: range, baseTrackID: track.trackID,
                                                            fit: fit, layers: layers)]
        } else {
            let layer = AVMutableVideoCompositionLayerInstruction(assetTrack: track)
            layer.setTransform(fit, at: .zero)
            let segment = AVMutableVideoCompositionInstruction()
            segment.timeRange = range
            segment.layerInstructions = [layer]
            segment.backgroundColor = CGColor(gray: 0, alpha: 1)
            result.instructions = [segment]
        }
        return result
    }

    /// Accepts the implicit transform and the explicitly written default attributes of a base track.
    private static func usesDefaultTransform(_ value: Any?) -> Bool {
        guard let value else { return true }
        guard let transform = value as? [String: Any] else { return false }
        let defaults: [String: Any] = [
            "coordinate_space": "normalized", "anchor": ["x": 0.5, "y": 0.5],
            "center": ["x": 0.5, "y": 0.5], "size": ["width": 1, "height": 1],
            "rotation_deg": 0, "scale": 1, "opacity": 1, "mirrored": false, "z_index": 0,
        ]
        return transform.allSatisfy { key, field in
            guard let expected = defaults[key] as? NSObject else { return false }
            return expected.isEqual(field)
        }
    }

    /// Resolves the local file path populated by the SDK's download staging code.
    static func sourceURL(_ track: [String: Any]) -> URL? {
        guard let source = track["source"] as? [String: Any],
              let path = source["local_path"] as? String, !path.isEmpty else { return nil }
        return URL(fileURLWithPath: path)
    }

    /// Opens the source with precise timing so that clip offsets can be resolved before export.
    private static func openAsset(_ path: URL) -> AVURLAsset {
        AVURLAsset(url: path, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
    }

    /// Returns the canonical app media failure without passing file paths or AVFoundation messages to JS.
    static func unsupported() -> SdkError {
        .FileOperationError(failure: PlatformRequestFailure(
            code: 9016, errorKey: "sdk.media_unsupported", displayMessage: "Native composition unavailable",
            requestId: nil, retryable: false, detailsJson: nil, retryClass: "R0"
        ))
    }
}
#endif
