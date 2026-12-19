import Foundation

public final class MpIOSPlatformMediaCompositionProcessor: PlatformMediaCompositionProcessor {
    private let timeoutSeconds: TimeInterval
    private var activeTasks: [String: MpNativeVideoCompressionHandle] = [:]
    private let lock = NSLock()

    public init(timeoutSeconds: TimeInterval = 180) {
        self.timeoutSeconds = timeoutSeconds
    }

    public func cancelCompositionTask(taskId: String) throws -> Bool {
        lock.lock()
        let handle = activeTasks.removeValue(forKey: taskId)
        lock.unlock()
        handle?.cancel()
        return handle != nil
    }

    /// Reports the resource exporter and, where available, the application timeline renderer.
    public func probeCompositionCapabilitiesJson() throws -> String {
        var capabilities: [String: Any] = [
            "engine": "ios-native-light-compressor-composition",
            "status": "available",
            "composition_schema_version": 1,
            "tracks": ["video"],
            "single_video_export": true,
            "orientation_policy": "bake",
            "unsupported_tracks": ["image", "tgs", "webm", "audio"],
        ]
        #if os(iOS) || os(macOS) || os(tvOS)
        capabilities["app_session"] = [
            "engine": "ios-avfoundation-composition",
            "tracks": ["video", "audio", "image", "tgs", "webm"],
            "webm_frame_source": "sdk_png_v1",
            "image_keyframe_interpolation": ["linear", "hold"],
        ]
        #endif
        return try jsonString(capabilities)
    }

    public func composeMediaJson(requestJson: String) throws -> String {
        let envelope = try jsonObject(requestJson)
        let taskId = string(envelope["task_id"]) ?? "platform-composition:\(UUID().uuidString)"
        let outputPath = try requireString(envelope["output_local_path"], "output_local_path")
        let composition = try jsonObject(try requireString(envelope["request_json"], "request_json"))
        if (composition["options"] as? [String: Any])?["app_session"] as? Bool == true {
            #if os(iOS) || os(macOS) || os(tvOS)
            return try composeApplicationVideo(composition, taskId: taskId, outputPath: outputPath)
            #else
            throw MpIOSPlatformMediaCompositionProcessorError.unsupported("Application video export unavailable")
            #endif
        }
        let sourcePath = try singleVideoSourcePath(composition)
        let output = composition["output"] as? [String: Any] ?? [:]

        let compressionRequest = try MpFileResourceFacade.nativeVideoCompressionRequestJson(
            inputPath: sourcePath,
            outputPath: outputPath,
            compressionOptionsJson: jsonString(compressionOptions(output))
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
            throw MpIOSPlatformMediaCompositionProcessorError.nativeCompositionFailed(
                "timeout after \(timeoutSeconds)s"
            )
        }
        let compressionResult = try jsonObject(compressionResultJson)
        guard compressionResult["status"] as? String == "completed" else {
            throw MpIOSPlatformMediaCompositionProcessorError.nativeCompositionFailed(compressionResultJson)
        }
        let finalOutputPath = string(compressionResult["output_path"]) ?? outputPath
        return try jsonString([
            "engine": "ios-native-light-compressor-composition",
            "output_local_path": finalOutputPath,
            "mime_type": "video/mp4",
            "result_json": jsonString([
                "engine": "ios-native-light-compressor-composition",
                "source_path": sourcePath,
                "orientation_policy": "bake",
                "compression": compressionResult,
            ]),
        ])
    }

    #if os(iOS) || os(macOS) || os(tvOS)
    /// Renders to a sibling draft, waits for cancellation to settle, and publishes a verified export.
    private func composeApplicationVideo(_ request: [String: Any], taskId: String, outputPath: String) throws -> String {
        let plan = try IOSAppVideoComposition(request: request)
        let destination = URL(fileURLWithPath: outputPath)
        let draft = destination.deletingLastPathComponent().appendingPathComponent(".mp-compose-\(UUID().uuidString).mp4")
        let files = Foundation.FileManager.default
        defer { try? files.removeItem(at: draft) }

        let export = try plan.export(to: draft)
        let done = DispatchSemaphore(value: 0)
        export.exportAsynchronously { done.signal() }
        let handle = MpNativeVideoCompressionHandle(taskId: taskId) { export.cancelExport() }
        lock.lock()
        activeTasks[taskId] = handle
        lock.unlock()
        defer {
            lock.lock()
            activeTasks.removeValue(forKey: taskId)
            lock.unlock()
        }
        guard done.wait(timeout: .now() + timeoutSeconds) == .success else {
            handle.cancel()
            done.wait()
            throw MpIOSPlatformMediaCompositionProcessorError.nativeCompositionFailed("export timed out")
        }
        guard export.status == .completed else { throw IOSAppVideoComposition.unsupported() }
        try plan.verify(draft)
        let result = try jsonString([
            "engine": "ios-avfoundation-composition",
            "output_local_path": outputPath,
            "mime_type": "video/mp4",
        ])
        try files.moveItem(at: draft, to: destination)
        return result
    }
    #endif

    private func singleVideoSourcePath(_ composition: [String: Any]) throws -> String {
        guard let timeline = composition["timeline"] as? [String: Any],
              let tracks = timeline["tracks"] as? [[String: Any]]
        else {
            throw MpIOSPlatformMediaCompositionProcessorError.invalidRequest(
                "InvalidTimeline: timeline.tracks is required"
            )
        }
        guard tracks.count == 1 else {
            throw MpIOSPlatformMediaCompositionProcessorError.unsupported(
                "UnsupportedMediaCompositionEngine: iOS native first stage supports single video track only"
            )
        }
        let track = tracks[0]
        guard string(track["kind"]) == "video" else {
            throw MpIOSPlatformMediaCompositionProcessorError.unsupported(
                "UnsupportedMediaCompositionEngine: iOS native first stage supports video track only"
            )
        }
        let source = track["source"] as? [String: Any] ?? [:]
        return try requireString(source["local_path"], "source.local_path")
    }

    private func compressionOptions(_ options: [String: Any]) -> [String: Any] {
        var value: [String: Any] = [
            "disable_audio": (string(options["audio_codec"]) ?? "aac") == "none",
            "output_container": string(options["container"]) ?? "mp4",
            "is_min_bitrate_check_enabled": true,
        ]
        if let preset = string(options["resolution_preset"]) {
            value["resolution_preset"] = preset
        }
        if let quality = string(options["quality"]) {
            value["quality"] = quality
        }
        if let bitrate = int64(options["target_bitrate"]) {
            value["video_bitrate"] = bitrate
        }
        return value
    }

    private func jsonObject(_ value: String) throws -> [String: Any] {
        guard let data = value.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            throw MpIOSPlatformMediaCompositionProcessorError.invalidRequest("invalid JSON: \(value)")
        }
        return object
    }

    private func jsonString(_ value: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    private func requireString(_ value: Any?, _ name: String) throws -> String {
        guard let value = string(value), !value.isEmpty else {
            throw MpIOSPlatformMediaCompositionProcessorError.invalidRequest("Missing required field: \(name)")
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
}

enum MpIOSPlatformMediaCompositionProcessorError: LocalizedError {
    case invalidRequest(String)
    case unsupported(String)
    case nativeCompositionFailed(String)

    var errorDescription: String? {
        switch self {
        case let .invalidRequest(message):
            return message
        case let .unsupported(message):
            return message
        case let .nativeCompositionFailed(message):
            return "Native media composition failed: \(message)"
        }
    }
}
