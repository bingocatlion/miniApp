import AVFoundation
import CoreGraphics
import Foundation

final class NativeCompressionCancellationToken {
    private let cancellation = NativeLightCompressorCancellation()

    func cancel() {
        cancellation.cancel()
    }

    func isCancelled() -> Bool {
        cancellation.isCancelled
    }

    var lightCompressorCancellation: NativeLightCompressorCancellation {
        cancellation
    }
}

final class LightCompressorAdapter {
    func start(
        taskId: String,
        request: NativeVideoCompressionRequest,
        token: NativeCompressionCancellationToken,
        onProgress: @escaping (String) -> Void,
        completion: @escaping (String) -> Void
    ) {
        DispatchQueue.global(qos: .utility).async {
            self.run(taskId: taskId, request: request, token: token, onProgress: onProgress, completion: completion)
        }
    }

    private func run(
        taskId: String,
        request: NativeVideoCompressionRequest,
        token: NativeCompressionCancellationToken,
        onProgress: @escaping (String) -> Void,
        completion: @escaping (String) -> Void
    ) {
        guard #available(iOS 14.0, tvOS 14.0, *) else {
            completion(failed(taskId: taskId, code: "unsupported_platform", message: "Native LightCompressor requires iOS/tvOS 14.0 or newer").toJson())
            return
        }
        guard request.input.kind == "local_file", let inputPath = request.input.localPath else {
            completion(failed(taskId: taskId, code: "invalid_request", message: "iOS native compression currently requires input.kind=local_file").toJson())
            return
        }
        guard request.output.kind == "local_file", let outputPath = request.output.localPath else {
            completion(failed(taskId: taskId, code: "invalid_request", message: "iOS native compression currently requires output.kind=local_file").toJson())
            return
        }
        guard Foundation.FileManager.default.fileExists(atPath: inputPath) else {
            completion(failed(taskId: taskId, code: "input_not_found", message: "Input video does not exist: \(inputPath)").toJson())
            return
        }

        let inputURL = URL(fileURLWithPath: inputPath)
        let outputURL = URL(fileURLWithPath: outputPath)
        try? Foundation.FileManager.default.removeItem(at: outputURL)

        let startedAt = Date()
        let sourceMetadata = readMetadata(inputURL)
        switch NativeVideoCompressionQualityPolicy.skipDecision(
            sourceBitrate: sourceMetadata.bitrate,
            sourceWidth: sourceMetadata.width,
            sourceHeight: sourceMetadata.height,
            options: request.options
        ) {
        case .copySource(let reason):
            copySource(
                inputURL: inputURL,
                outputURL: outputURL,
                taskId: taskId,
                request: request,
                startedAt: startedAt,
                reason: reason,
                completion: completion
            )
            return
        case .encode:
            break
        }

        let completeOnce = CompletionOnce(completion)
        let compressor = NativeLightCompressorIOS()
        let video = NativeLightCompressorIOS.Video(
            source: inputURL,
            destination: outputURL,
            outputFileType: outputFileType(for: request.options.outputContainer),
            configuration: NativeLightCompressorIOS.Video.Configuration(
                quality: request.options.quality.toLightCompressorQuality(),
                isMinBitrateCheckEnabled: request.options.isMinBitrateCheckEnabled,
                videoBitrateInMbps: request.options.videoBitrateMbps,
                disableAudio: request.options.disableAudio,
                keepOriginalResolution: request.options.keepOriginalResolution,
                videoSize: videoSize(for: request.options)
            )
        )

        compressor.compressVideo(
            videos: [video],
            cancellation: token.lightCompressorCancellation,
            progressQueue: DispatchQueue.global(qos: .utility),
            progressHandler: { progress in
                onProgress(self.progressJson(taskId: taskId, progress: progress.percentCompleted))
            },
            completion: { result in
                switch result {
                case .onStart:
                    onProgress(self.progressJson(taskId: taskId, progress: 0.0))
                case .onSuccess(_, let url):
                    let metadata = self.readMetadata(url)
                    let size = (try? Foundation.FileManager.default.attributesOfItem(atPath: url.path)[Foundation.FileAttributeKey.size] as? NSNumber)?.uint64Value ?? 0
                    completeOnce.call(
                        NativeVideoCompressionResult(
                            engine: "native-light-compressor",
                            platform: "ios",
                            status: .completed,
                            taskId: taskId,
                            inputPath: inputPath,
                            outputPath: url.path,
                            outputSize: size,
                            quality: request.options.quality,
                            durationMs: UInt64(Date().timeIntervalSince(startedAt) * 1000),
                            width: metadata.width,
                            height: metadata.height,
                            videoCodec: metadata.codec ?? "h264",
                            audioCopied: !request.options.disableAudio && metadata.hasAudio,
                            sourceCopied: false,
                            skippedReencode: false,
                            skipReason: nil,
                            errorCode: nil,
                            message: nil
                        ).toJson()
                    )
                case .onFailure(_, let error):
                    self.cleanup(outputURL)
                    completeOnce.call(self.failed(taskId: taskId, code: self.errorCode(for: error.title), message: error.title).toJson())
                case .onCancelled:
                    self.cleanup(outputURL)
                    completeOnce.call(self.cancelled(taskId: taskId).toJson())
                }
            }
        )
    }

    private struct OutputMetadata {
        let width: Int?
        let height: Int?
        let codec: String?
        let hasAudio: Bool
        let bitrate: Int?
    }

    private func videoSize(for options: NativeVideoCompressionOptions) -> CGSize? {
        NativeVideoCompressionSizing.targetSize(for: options)
    }

    private func outputFileType(for container: String) -> AVFileType {
        container == "mov" ? .mov : .mp4
    }

    private func readMetadata(_ outputURL: URL) -> OutputMetadata {
        let asset = AVURLAsset(url: outputURL)
        let videoTrack = asset.tracks(withMediaType: .video).first
        let size = videoTrack?.naturalSize.applying(videoTrack?.preferredTransform ?? .identity)
        let codec = videoTrack.flatMap { trackCodec($0) }
        return OutputMetadata(
            width: size.map { Int(abs($0.width)) },
            height: size.map { Int(abs($0.height)) },
            codec: codec,
            hasAudio: asset.tracks(withMediaType: .audio).isEmpty == false,
            bitrate: videoTrack.map { Int($0.estimatedDataRate) }
        )
    }

    private func copySource(
        inputURL: URL,
        outputURL: URL,
        taskId: String,
        request: NativeVideoCompressionRequest,
        startedAt: Date,
        reason: NativeVideoCompressionSkipReason,
        completion: @escaping (String) -> Void
    ) {
        do {
            try Foundation.FileManager.default.copyItem(at: inputURL, to: outputURL)
            let metadata = readMetadata(outputURL)
            let size = (try? Foundation.FileManager.default.attributesOfItem(atPath: outputURL.path)[Foundation.FileAttributeKey.size] as? NSNumber)?.uint64Value ?? 0
            completion(
                NativeVideoCompressionResult(
                    engine: "native-light-compressor",
                    platform: "ios",
                    status: .completed,
                    taskId: taskId,
                    inputPath: inputURL.path,
                    outputPath: outputURL.path,
                    outputSize: size,
                    quality: request.options.quality,
                    durationMs: UInt64(Date().timeIntervalSince(startedAt) * 1000),
                    width: metadata.width,
                    height: metadata.height,
                    videoCodec: metadata.codec,
                    audioCopied: metadata.hasAudio,
                    sourceCopied: true,
                    skippedReencode: true,
                    skipReason: reason,
                    errorCode: nil,
                    message: "source quality is below selected target; copied source without re-encoding"
                ).toJson()
            )
        } catch {
            completion(failed(taskId: taskId, code: "copy_failed", message: error.localizedDescription).toJson())
        }
    }

    private func trackCodec(_ track: AVAssetTrack) -> String? {
        guard let description = track.formatDescriptions.first else {
            return nil
        }
        let subtype = CMFormatDescriptionGetMediaSubType(description as! CMFormatDescription)
        switch subtype {
        case kCMVideoCodecType_H264:
            return "h264"
        case kCMVideoCodecType_HEVC:
            return "hevc"
        default:
            return nil
        }
    }

    private func progressJson(taskId: String, progress: Double) -> String {
        let value: [String: Any] = [
            "algorithm": "lightcompressor-ios-avassetreader-avassetwriter",
            "engine": "native-light-compressor",
            "platform": "ios",
            "task_id": taskId,
            "status": "running",
            "progress": min(100.0, max(0.0, progress)),
        ]
        let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data ?? Data("{}".utf8), encoding: .utf8) ?? "{}"
    }

    private func errorCode(for message: String) -> String {
        if message.contains("Cannot find video track") || message.contains("bitrate") {
            return message.contains("bitrate") ? "bitrate_too_low" : "metadata_unavailable"
        }
        if message.contains("reader") || message.contains("Reader") {
            return "reader_unavailable"
        }
        if message.contains("writer") || message.contains("Writer") {
            return "writer_unavailable"
        }
        return "internal_error"
    }

    private func failed(taskId: String, code: String, message: String) -> NativeVideoCompressionResult {
        NativeVideoCompressionResult(
            engine: "native-light-compressor",
            platform: "ios",
            status: .failed,
            taskId: taskId,
            inputPath: nil,
            outputPath: nil,
            outputSize: nil,
            quality: nil,
            durationMs: nil,
            width: nil,
            height: nil,
            videoCodec: nil,
            audioCopied: nil,
            sourceCopied: nil,
            skippedReencode: nil,
            skipReason: nil,
            errorCode: code,
            message: message
        )
    }

    private func cancelled(taskId: String) -> NativeVideoCompressionResult {
        NativeVideoCompressionResult(
            engine: "native-light-compressor",
            platform: "ios",
            status: .cancelled,
            taskId: taskId,
            inputPath: nil,
            outputPath: nil,
            outputSize: nil,
            quality: nil,
            durationMs: nil,
            width: nil,
            height: nil,
            videoCodec: nil,
            audioCopied: nil,
            sourceCopied: nil,
            skippedReencode: nil,
            skipReason: nil,
            errorCode: nil,
            message: nil
        )
    }

    private func cleanup(_ outputURL: URL) {
        try? Foundation.FileManager.default.removeItem(at: outputURL)
    }
}

private extension NativeVideoCompressionQuality {
    func toLightCompressorQuality() -> NativeLightCompressorQuality {
        switch self {
        case .veryHigh:
            return .veryHigh
        case .high:
            return .high
        case .medium:
            return .medium
        case .low:
            return .low
        case .veryLow:
            return .veryLow
        }
    }
}

private extension Progress {
    var percentCompleted: Double {
        guard totalUnitCount > 0 else {
            return 0.0
        }
        return Double(completedUnitCount) / Double(totalUnitCount) * 100.0
    }
}

private final class CompletionOnce {
    private let lock = NSLock()
    private let completion: (String) -> Void
    private var called = false

    init(_ completion: @escaping (String) -> Void) {
        self.completion = completion
    }

    func call(_ value: String) {
        lock.lock()
        if called {
            lock.unlock()
            return
        }
        called = true
        lock.unlock()
        completion(value)
    }
}
