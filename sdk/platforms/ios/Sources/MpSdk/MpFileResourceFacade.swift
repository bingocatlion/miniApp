import Foundation

public final class MpFileResourceFacade {
    private let fileManager: FileManager

    /// Creates a facade after its native media processors are registered.
    public init(fileManager: FileManager) async {
        self.fileManager = fileManager
        await registerPlatformMediaProcessor()
        await registerPlatformMediaCompositionProcessor()
    }

    /// Registers the iOS processor for video upload preparation.
    public func registerPlatformMediaProcessor(timeoutSeconds: TimeInterval = 180) async {
        await fileManager.setPlatformMediaProcessor(
            processor: MpIOSPlatformMediaProcessor(timeoutSeconds: timeoutSeconds)
        )
    }

    /// Registers the iOS processor for media composition.
    public func registerPlatformMediaCompositionProcessor(timeoutSeconds: TimeInterval = 180) async {
        await fileManager.setPlatformMediaCompositionProcessor(
            processor: MpIOSPlatformMediaCompositionProcessor(timeoutSeconds: timeoutSeconds)
        )
    }

    public func prepareLocalFileFromUrlJson(
        url: URL,
        filename: String? = nil,
        mimeType: String? = nil
    ) async throws -> String {
        let data = try await readData(from: url)
        return try await fileManager.prepareLocalFileFromBytesJson(
            fileData: data,
            filename: normalizedFilename(filename, url: url),
            mimeType: mimeType
        )
    }

    public func prepareAndUploadFileFromUrlJson(
        url: URL,
        filename: String? = nil,
        mimeType: String? = nil,
        uploadOptionsJson: String? = nil,
        progressListener: ProgressListener? = nil
    ) async throws -> String {
        let data = try await readData(from: url)
        return try await fileManager.prepareAndUploadFileFromBytesJson(
            fileData: data,
            filename: normalizedFilename(filename, url: url),
            mimeType: mimeType,
            uploadOptionsJson: uploadOptionsJson,
            progressListener: progressListener
        )
    }

    public func prepareAndUploadVideoWithCoverJson(
        videoUrl: URL,
        coverUrl: URL,
        optionsJson: String? = nil,
        progressListener: ProgressListener? = nil
    ) async throws -> String {
        let videoHandleJson = try await prepareLocalFileFromUrlJson(url: videoUrl)
        let coverHandleJson = try await prepareLocalFileFromUrlJson(url: coverUrl)
        let videoLocalFileId = try requireFileId(videoHandleJson, label: "video")
        let coverLocalFileId = try requireFileId(coverHandleJson, label: "cover")
        return try await fileManager.prepareAndUploadVideoWithCoverJson(
            videoLocalFileId: videoLocalFileId,
            coverLocalFileId: coverLocalFileId,
            optionsJson: optionsJson,
            progressListener: progressListener
        )
    }

    public func prepareAndUploadNativeCompressedVideoWithCoverJson(
        videoUrl: URL,
        coverUrl: URL,
        compressionOptionsJson: String? = nil,
        uploadOptionsJson: String? = nil,
        progressListener: ProgressListener? = nil,
        timeoutSeconds: TimeInterval = 180
    ) async throws -> String {
        let outputUrl = try compressNativeVideoToTemporaryUrl(
            videoUrl: videoUrl,
            compressionOptionsJson: compressionOptionsJson,
            progressListener: progressListener,
            timeoutSeconds: timeoutSeconds
        )
        defer {
            try? Foundation.FileManager.default.removeItem(at: outputUrl)
        }

        let compressedHandleJson = try await fileManager.prepareLocalFileFromPathJson(
            localPath: outputUrl.path,
            mimeType: "video/mp4"
        )
        let coverHandleJson = try await prepareLocalFileFromUrlJson(url: coverUrl)
        let videoLocalFileId = try requireFileId(compressedHandleJson, label: "native compressed video")
        let coverLocalFileId = try requireFileId(coverHandleJson, label: "cover")
        return try await fileManager.prepareAndUploadVideoWithCoverJson(
            videoLocalFileId: videoLocalFileId,
            coverLocalFileId: coverLocalFileId,
            optionsJson: Self.uploadOptionsWithoutRustTranscode(uploadOptionsJson),
            progressListener: progressListener
        )
    }

    public func prepareAndUploadNativeCompressedVideoJson(
        videoUrl: URL,
        compressionOptionsJson: String? = nil,
        thumbnailOptionsJson: String? = nil,
        uploadOptionsJson: String? = nil,
        progressListener: ProgressListener? = nil,
        timeoutSeconds: TimeInterval = 180
    ) async throws -> String {
        let outputUrl = try compressNativeVideoToTemporaryUrl(
            videoUrl: videoUrl,
            compressionOptionsJson: compressionOptionsJson,
            progressListener: progressListener,
            timeoutSeconds: timeoutSeconds
        )
        let coverUrl = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("mp-native-cover-\(UUID().uuidString).\(Self.thumbnailExtension(thumbnailOptionsJson))")
        try? Foundation.FileManager.default.removeItem(at: coverUrl)
        defer {
            try? Foundation.FileManager.default.removeItem(at: outputUrl)
            try? Foundation.FileManager.default.removeItem(at: coverUrl)
        }

        progressListener?.onStageChanged(
            stageName: "native_video_thumbnail",
            stageDescription: "Extracting video cover with iOS native media stack"
        )
        let thumbnailRequestJson = try Self.nativeVideoThumbnailRequestJson(
            inputPath: outputUrl.path,
            outputPath: coverUrl.path,
            thumbnailOptionsJson: thumbnailOptionsJson
        )
        let thumbnailResultJson = try MpNativeVideoThumbnailExtractor()
            .extractThumbnailJson(requestJson: thumbnailRequestJson)
        guard let thumbnailData = thumbnailResultJson.data(using: .utf8),
              let thumbnailResult = try JSONSerialization.jsonObject(with: thumbnailData) as? [String: Any],
              thumbnailResult["status"] as? String == "completed"
        else {
            throw MpFileResourceFacadeError.nativeThumbnailFailed(thumbnailResultJson)
        }

        let compressedHandleJson = try await fileManager.prepareLocalFileFromPathJson(
            localPath: outputUrl.path,
            mimeType: "video/mp4"
        )
        let coverHandleJson = try await fileManager.prepareLocalFileFromPathJson(
            localPath: thumbnailResult["output_path"] as? String ?? coverUrl.path,
            mimeType: thumbnailResult["mime_type"] as? String ?? Self.thumbnailMimeType(thumbnailOptionsJson)
        )
        let videoLocalFileId = try requireFileId(compressedHandleJson, label: "native compressed video")
        let coverLocalFileId = try requireFileId(coverHandleJson, label: "native extracted cover")
        return try await fileManager.prepareAndUploadVideoWithCoverJson(
            videoLocalFileId: videoLocalFileId,
            coverLocalFileId: coverLocalFileId,
            optionsJson: Self.uploadOptionsWithoutRustTranscode(uploadOptionsJson),
            progressListener: progressListener
        )
    }

    public func getOrPrepareFileJson(
        fileId: String,
        optionsJson: String? = nil,
        progressListener: ProgressListener? = nil
    ) async throws -> String {
        try await fileManager.getOrPrepareFileJson(
            fileId: fileId,
            optionsJson: optionsJson,
            progressListener: progressListener
        )
    }

    public func getOrPrepareMediaJson(
        fileId: String,
        optionsJson: String? = nil,
        progressListener: ProgressListener? = nil
    ) async throws -> String {
        try await fileManager.getOrPrepareMediaJson(
            fileId: fileId,
            optionsJson: optionsJson,
            progressListener: progressListener
        )
    }

    public func releaseUsableFile(handleId: String) async throws {
        try await fileManager.releaseUsableFile(handleId: handleId)
    }

    /// Reads the file while holding its security-scoped grant.
    private func readData(from url: URL) async throws -> Data {
        try await Task.detached {
            let access = url.startAccessingSecurityScopedResource()
            defer {
                if access {
                    url.stopAccessingSecurityScopedResource()
                }
            }
            return try Data(contentsOf: url)
        }.value
    }

    private func normalizedFilename(_ filename: String?, url: URL) -> String {
        let trimmed = filename?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let trimmed, !trimmed.isEmpty {
            return trimmed
        }
        let last = url.lastPathComponent.trimmingCharacters(in: .whitespacesAndNewlines)
        return last.isEmpty ? "mp-file" : last
    }

    public static func nativeVideoCompressionRequestJson(
        inputPath: String,
        outputPath: String,
        compressionOptionsJson: String? = nil
    ) throws -> String {
        var options: [String: Any] = [:]
        if let compressionOptionsJson,
           !compressionOptionsJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let data = compressionOptionsJson.data(using: .utf8),
           let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any] {
            options = parsed
        }
        if options["quality"] == nil {
            options["quality"] = "medium"
        }
        if options["is_min_bitrate_check_enabled"] == nil {
            options["is_min_bitrate_check_enabled"] = true
        }
        if options["disable_audio"] == nil {
            options["disable_audio"] = false
        }
        if options["output_container"] == nil {
            options["output_container"] = "mp4"
        }
        let value: [String: Any] = [
            "input": [
                "kind": "local_file",
                "local_path": inputPath,
            ],
            "output": [
                "kind": "local_file",
                "local_path": outputPath,
            ],
            "options": options,
        ]
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    public static func nativeVideoThumbnailRequestJson(
        inputPath: String,
        outputPath: String,
        thumbnailOptionsJson: String? = nil
    ) throws -> String {
        var options: [String: Any] = [:]
        if let thumbnailOptionsJson,
           !thumbnailOptionsJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           let data = thumbnailOptionsJson.data(using: .utf8),
           let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any] {
            options = parsed
        }
        if options["format"] == nil && options["cover_format"] == nil {
            options["format"] = "jpg"
        }
        if options["quality"] == nil && options["cover_quality"] == nil {
            options["quality"] = 80
        }
        if options["time_ms"] == nil && options["cover_time_ms"] == nil {
            options["time_ms"] = 0
        }
        let value: [String: Any] = [
            "input": [
                "kind": "local_file",
                "local_path": inputPath,
            ],
            "output": [
                "kind": "local_file",
                "local_path": outputPath,
            ],
            "options": options,
        ]
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    public static func uploadOptionsWithoutRustTranscode(_ optionsJson: String?) throws -> String? {
        guard let optionsJson,
              !optionsJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else {
            return nil
        }
        guard let data = optionsJson.data(using: .utf8),
              var value = try JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return optionsJson
        }
        value.removeValue(forKey: "transcode")
        let encoded = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: encoded, encoding: .utf8) ?? "{}"
    }

    public static func forwardNativeCompressionProgress(
        _ progressJson: String,
        progressListener: ProgressListener?
    ) {
        guard let progressListener,
              let data = progressJson.data(using: .utf8),
              let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return
        }
        let rawProgress = value["progress"] as? Double ?? 0.0
        let progress = UInt64(min(100.0, max(0.0, rawProgress)))
        progressListener.onProgress(current: progress, total: 100)
        switch value["status"] as? String {
        case "cancelled":
            progressListener.onCancelled()
        case "failed":
            progressListener.onError(
                errorMessage: value["message"] as? String ?? "iOS native video compression failed"
            )
        default:
            break
        }
    }

    private func requireFileId(_ handleJson: String, label: String) throws -> String {
        guard let data = handleJson.data(using: .utf8),
              let json = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let fileId = json["file_id"] as? String,
              !fileId.isEmpty
        else {
            throw MpFileResourceFacadeError.missingFileId(label)
        }
        return fileId
    }

    private func compressNativeVideoToTemporaryUrl(
        videoUrl: URL,
        compressionOptionsJson: String?,
        progressListener: ProgressListener?,
        timeoutSeconds: TimeInterval
    ) throws -> URL {
        let access = videoUrl.startAccessingSecurityScopedResource()
        defer {
            if access {
                videoUrl.stopAccessingSecurityScopedResource()
            }
        }

        let outputUrl = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("mp-native-video-\(UUID().uuidString).mp4")
        try? Foundation.FileManager.default.removeItem(at: outputUrl)

        let requestJson = try Self.nativeVideoCompressionRequestJson(
            inputPath: videoUrl.path,
            outputPath: outputUrl.path,
            compressionOptionsJson: compressionOptionsJson
        )
        let semaphore = DispatchSemaphore(value: 0)
        var resultJson = "{}"
        let compressor = MpNativeVideoCompressor()
        progressListener?.onStageChanged(
            stageName: "native_video_compression",
            stageDescription: "Compressing video with iOS native LightCompressor"
        )
        _ = try compressor.startCompressionJson(
            requestJson: requestJson,
            onProgress: { value in
                Self.forwardNativeCompressionProgress(value, progressListener: progressListener)
            },
            completion: { value in
                resultJson = value
                semaphore.signal()
            }
        )
        guard semaphore.wait(timeout: .now() + timeoutSeconds) == .success else {
            try? Foundation.FileManager.default.removeItem(at: outputUrl)
            throw MpFileResourceFacadeError.nativeCompressionFailed("timeout after \(timeoutSeconds)s")
        }
        guard let data = resultJson.data(using: .utf8),
              let result = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              result["status"] as? String == "completed"
        else {
            try? Foundation.FileManager.default.removeItem(at: outputUrl)
            throw MpFileResourceFacadeError.nativeCompressionFailed(resultJson)
        }
        if let outputPath = result["output_path"] as? String,
           outputPath != outputUrl.path {
            let actualUrl = URL(fileURLWithPath: outputPath)
            guard Foundation.FileManager.default.fileExists(atPath: actualUrl.path) else {
                throw MpFileResourceFacadeError.nativeCompressionFailed(
                    "output file missing: \(outputPath)"
                )
            }
            try? Foundation.FileManager.default.removeItem(at: outputUrl)
            try Foundation.FileManager.default.copyItem(at: actualUrl, to: outputUrl)
        }
        return outputUrl
    }

    public static func thumbnailExtension(_ thumbnailOptionsJson: String?) -> String {
        thumbnailFormat(thumbnailOptionsJson) == "png" ? "png" : "jpg"
    }

    public static func thumbnailMimeType(_ thumbnailOptionsJson: String?) -> String {
        thumbnailFormat(thumbnailOptionsJson) == "png" ? "image/png" : "image/jpeg"
    }

    private static func thumbnailFormat(_ thumbnailOptionsJson: String?) -> String {
        guard let thumbnailOptionsJson,
              !thumbnailOptionsJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let data = thumbnailOptionsJson.data(using: .utf8),
              let options = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else {
            return "jpg"
        }
        return ((options["format"] as? String) ?? (options["cover_format"] as? String) ?? "jpg")
            .lowercased()
    }
}

public enum MpFileResourceFacadeError: LocalizedError {
    case missingFileId(String)
    case nativeCompressionFailed(String)
    case nativeThumbnailFailed(String)

    public var errorDescription: String? {
        switch self {
        case let .missingFileId(label):
            return "Missing \(label) file_id in prepared handle JSON"
        case let .nativeCompressionFailed(message):
            return "Native video compression failed: \(message)"
        case let .nativeThumbnailFailed(message):
            return "Native video thumbnail extraction failed: \(message)"
        }
    }
}
