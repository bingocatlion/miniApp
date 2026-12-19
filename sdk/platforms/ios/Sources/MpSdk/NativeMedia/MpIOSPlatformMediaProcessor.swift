import AudioToolbox
import AVFoundation
import Foundation

public final class MpIOSPlatformMediaProcessor: PlatformMediaProcessor {
    private let timeoutSeconds: TimeInterval
    private var activeTasks: [String: MpNativeVideoCompressionHandle] = [:]
    private let lock = NSLock()

    public init(timeoutSeconds: TimeInterval = 180) {
        self.timeoutSeconds = timeoutSeconds
    }

    public func cancelMediaTask(taskId: String) throws {
        lock.lock()
        let handle = activeTasks.removeValue(forKey: taskId)
        lock.unlock()
        handle?.cancel()
    }

    public func probeCapabilitiesJson() throws -> String {
        MpNativeVideoCompressor().probeCapabilitiesJson()
    }

    public func processVideoUploadJson(requestJson: String) throws -> String {
        guard let data = requestJson.data(using: .utf8),
              let request = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            throw MpIOSPlatformMediaProcessorError.invalidRequest("request_json is not a JSON object")
        }
        let taskId = string(request["task_id"]) ?? "platform-media:\(UUID().uuidString)"
        let inputPath = try requireString(request["input_local_path"], "input_local_path")
        let outputVideoPath = try requireString(request["output_video_path"], "output_video_path")
        let outputCoverPath = try requireString(request["output_cover_path"], "output_cover_path")
        let transcodeOptions = request["transcode_options"] as? [String: Any] ?? [:]
        if request["operation"] as? String == "transcode" {
            return try transcode(taskId: taskId, input: inputPath, output: outputVideoPath,
                                 cover: outputCoverPath, options: transcodeOptions)
        }
        let coverOptions = request["cover_options"] as? [String: Any] ?? [:]

        let compressionRequest = try MpFileResourceFacade.nativeVideoCompressionRequestJson(
            inputPath: inputPath,
            outputPath: outputVideoPath,
            compressionOptionsJson: jsonString(compressionOptions(transcodeOptions))
        )
        let semaphore = DispatchSemaphore(value: 0)
        var compressionResultJson = "{}"
        let handle = try MpNativeVideoCompressor().startCompressionJson(
            requestJson: compressionRequest,
            onProgress: { _ in },
            completion: { value in
                compressionResultJson = value
                semaphore.signal()
            }
        )
        lock.lock()
        activeTasks[taskId] = handle
        lock.unlock()
        defer {
            lock.lock()
            activeTasks.removeValue(forKey: taskId)
            lock.unlock()
        }
        guard semaphore.wait(timeout: .now() + timeoutSeconds) == .success else {
            handle.cancel()
            throw MpIOSPlatformMediaProcessorError.nativeCompressionFailed(
                "timeout after \(timeoutSeconds)s"
            )
        }
        let compressionResult = try jsonObject(compressionResultJson)
        guard compressionResult["status"] as? String == "completed" else {
            throw MpIOSPlatformMediaProcessorError.nativeCompressionFailed(compressionResultJson)
        }
        let finalVideoPath = string(compressionResult["output_path"]) ?? outputVideoPath

        let thumbnailRequest = try MpFileResourceFacade.nativeVideoThumbnailRequestJson(
            inputPath: finalVideoPath,
            outputPath: outputCoverPath,
            thumbnailOptionsJson: jsonString(MpIOSPlatformMediaProcessorOptions.thumbnailOptions(coverOptions))
        )
        let thumbnailResultJson = try MpNativeVideoThumbnailExtractor()
            .extractThumbnailJson(requestJson: thumbnailRequest)
        let thumbnailResult = try jsonObject(thumbnailResultJson)
        guard thumbnailResult["status"] as? String == "completed" else {
            throw MpIOSPlatformMediaProcessorError.nativeThumbnailFailed(thumbnailResultJson)
        }

        return try jsonString([
            "engine": "ios-native-light-compressor",
            "output_video_path": finalVideoPath,
            "output_cover_path": string(thumbnailResult["output_path"]) ?? outputCoverPath,
            "video_mime_type": "video/mp4",
            "cover_mime_type": string(thumbnailResult["mime_type"])
                ?? MpIOSPlatformMediaProcessorOptions.coverMimeType(coverOptions),
            "video_result_json": jsonString(compressionResult),
            "cover_result_json": jsonString(thumbnailResult),
            "result_json": jsonString([
                "engine": "ios-native-light-compressor",
                "compression": compressionResult,
                "thumbnail": thumbnailResult,
            ]),
        ])
    }

    /// Exports MP4 with an explicit video codec and verifies both tracks before reporting success.
    private func transcode(
        taskId: String, input: String, output: String, cover: String, options: [String: Any]
    ) throws -> String {
        guard let codec = string(options["video_codec"]) else { throw unsupportedTranscode() }
        let preset: String
        switch codec {
        case "h264": preset = AVAssetExportPresetHighestQuality
        case "hevc":
            if #available(iOS 11.0, macOS 10.13, tvOS 11.0, *) {
                preset = AVAssetExportPresetHEVCHighestQuality
            } else {
                throw unsupportedTranscode()
            }
        default: throw unsupportedTranscode()
        }
        guard string(options["container"]) == "mp4", string(options["audio_codec"]) == "aac" else {
            throw unsupportedTranscode()
        }
        let source = AVURLAsset(url: URL(fileURLWithPath: input))
        guard let export = AVAssetExportSession(asset: source, presetName: preset),
              export.supportedFileTypes.contains(.mp4) else {
            throw unsupportedTranscode()
        }
        let destination = URL(fileURLWithPath: output)
        export.outputURL = destination
        export.outputFileType = .mp4
        let completion = DispatchSemaphore(value: 0)
        export.exportAsynchronously { completion.signal() }
        let handle = MpNativeVideoCompressionHandle(taskId: taskId) { export.cancelExport() }
        lock.lock()
        activeTasks[taskId] = handle
        lock.unlock()
        defer {
            lock.lock()
            activeTasks.removeValue(forKey: taskId)
            lock.unlock()
        }
        guard completion.wait(timeout: .now() + timeoutSeconds) == .success else {
            handle.cancel()
            completion.wait()
            throw MpIOSPlatformMediaProcessorError.nativeCompressionFailed("transcode timed out")
        }
        guard export.status == .completed else { throw unsupportedTranscode() }
        let asset = AVURLAsset(url: destination)
        let videoTracks = asset.tracks(withMediaType: .video)
        let audioTracks = asset.tracks(withMediaType: .audio)
        let hevcInBandParameterSets: FourCharCode = 0x68657631 // "hev1"
        let videoTypes: Set<FourCharCode> = codec == "hevc"
            ? [kCMVideoCodecType_HEVC, hevcInBandParameterSets] : [kCMVideoCodecType_H264]
        let audioTypes: Set<FourCharCode> = [kAudioFormatMPEG4AAC, kAudioFormatMPEG4AAC_HE, kAudioFormatMPEG4AAC_HE_V2]
        let sourceHasAudio = !source.tracks(withMediaType: .audio).isEmpty
        guard videoTracks.count == 1, tracks(videoTracks, use: videoTypes),
              sourceHasAudio == !audioTracks.isEmpty, tracks(audioTracks, use: audioTypes) else {
            throw unsupportedTranscode()
        }
        let receipt: [String: Any] = ["video_codec": codec, "audio_codec": sourceHasAudio ? "aac" as Any : NSNull()]
        return try jsonString([
            "engine": "ios-avfoundation-transcode",
            "output_video_path": output,
            "output_cover_path": cover,
            "video_mime_type": "video/mp4",
            "video_result_json": jsonString(receipt),
        ])
    }

    /// Accepts only samples whose recorded formats match the requested codec family.
    private func tracks(_ tracks: [AVAssetTrack], use codecs: Set<FourCharCode>) -> Bool {
        tracks.allSatisfy { track in
            let formats = track.formatDescriptions as? [CMFormatDescription] ?? []
            return !formats.isEmpty && formats.allSatisfy { codecs.contains(CMFormatDescriptionGetMediaSubType($0)) }
        }
    }

    /// Returns the stable SDK media error with no AVFoundation or filesystem diagnostics.
    private func unsupportedTranscode() -> SdkError {
        .FileOperationError(failure: PlatformRequestFailure(
            code: 9016, errorKey: "sdk.media_unsupported", displayMessage: "Native codecs unavailable",
            requestId: nil, retryable: false, detailsJson: nil, retryClass: "R0"
        ))
    }

    private func compressionOptions(_ options: [String: Any]) -> [String: Any] {
        var value: [String: Any] = [
            "disable_audio": bool(options["disable_audio"]) ?? false,
            "output_container": string(options["container"]) ?? "mp4",
            "is_min_bitrate_check_enabled": bool(options["keep_original_when_smaller"]) ?? true,
        ]
        if let preset = string(options["resolution_preset"]) {
            value["resolution_preset"] = preset
        }
        if let quality = string(options["quality"]) {
            value["quality"] = quality
        }
        if let bitrate = int64(options["target_bitrate"]), bitrate > 0 {
            value["video_bitrate"] = bitrate / 1_000_000 + (bitrate % 1_000_000 == 0 ? 0 : 1)
        }
        return value
    }

    private func jsonObject(_ value: String) throws -> [String: Any] {
        guard let data = value.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            throw MpIOSPlatformMediaProcessorError.invalidRequest("invalid JSON: \(value)")
        }
        return object
    }

    private func jsonString(_ value: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    private func requireString(_ value: Any?, _ name: String) throws -> String {
        guard let value = string(value), !value.isEmpty else {
            throw MpIOSPlatformMediaProcessorError.invalidRequest("Missing required field: \(name)")
        }
        return value
    }

    private func string(_ value: Any?) -> String? {
        switch value {
        case let value as String:
            return value
        case let value as NSNumber:
            return value.stringValue
        default:
            return nil
        }
    }

    private func int64(_ value: Any?) -> Int64? {
        switch value {
        case let value as Int:
            return Int64(value)
        case let value as Int64:
            return value
        case let value as UInt64:
            return Int64(value)
        case let value as NSNumber:
            return value.int64Value
        case let value as String:
            return Int64(value)
        default:
            return nil
        }
    }

    private func bool(_ value: Any?) -> Bool? {
        switch value {
        case let value as Bool:
            return value
        case let value as NSNumber:
            return value.boolValue
        case let value as String:
            return (value as NSString).boolValue
        default:
            return nil
        }
    }
}

enum MpIOSPlatformMediaProcessorOptions {
    static func thumbnailOptions(_ options: [String: Any]) -> [String: Any] {
        [
            "time_ms": int64(options["cover_time_ms"]) ?? int64(options["time_ms"]) ?? 0,
            "quality": min(
                100,
                max(1, Int(int64(options["cover_quality"]) ?? int64(options["quality"]) ?? 80))
            ),
            "format": coverFormat(options),
        ]
    }

    static func coverMimeType(_ options: [String: Any]) -> String {
        coverFormat(options) == "png" ? "image/png" : "image/jpeg"
    }

    private static func coverFormat(_ options: [String: Any]) -> String {
        let raw = string(options["cover_format"]) ?? string(options["format"]) ?? "jpg"
        return raw.lowercased() == "png" ? "png" : "jpg"
    }

    private static func string(_ value: Any?) -> String? {
        switch value {
        case let value as String:
            return value
        case let value as NSNumber:
            return value.stringValue
        default:
            return nil
        }
    }

    private static func int64(_ value: Any?) -> Int64? {
        switch value {
        case let value as Int:
            return Int64(value)
        case let value as Int64:
            return value
        case let value as UInt64:
            return Int64(value)
        case let value as NSNumber:
            return value.int64Value
        case let value as String:
            return Int64(value)
        default:
            return nil
        }
    }
}

enum MpIOSPlatformMediaProcessorError: LocalizedError {
    case invalidRequest(String)
    case nativeCompressionFailed(String)
    case nativeThumbnailFailed(String)

    var errorDescription: String? {
        switch self {
        case let .invalidRequest(message):
            return message
        case let .nativeCompressionFailed(message):
            return "Native video compression failed: \(message)"
        case let .nativeThumbnailFailed(message):
            return "Native video thumbnail extraction failed: \(message)"
        }
    }
}
