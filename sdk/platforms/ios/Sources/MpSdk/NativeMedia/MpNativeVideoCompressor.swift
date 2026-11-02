import Foundation

public final class MpNativeVideoCompressionHandle {
    public let taskId: String
    private let cancelBlock: () -> Void

    init(taskId: String, cancelBlock: @escaping () -> Void) {
        self.taskId = taskId
        self.cancelBlock = cancelBlock
    }

    public func cancel() {
        cancelBlock()
    }
}

public final class MpNativeVideoCompressor {
    public init() {}

    public func probeCapabilitiesJson() -> String {
        let available: Bool
        #if os(iOS) || os(tvOS)
        if #available(iOS 14.0, tvOS 14.0, *) {
            available = true
        } else {
            available = false
        }
        #else
        available = false
        #endif

        let value: [String: Any] = [
            "engine": "native-light-compressor",
            "engine_role": "optional-native",
            "sdk_core_media_default": "linked-ffmpeg",
            "platform": "ios",
            "available": available,
            "video_codec": "h264",
            "container": "mp4",
            "resolution_presets": ["240p", "360p", "480p", "720p", "1080p"],
            "min_os": "iOS 14.0",
        ]
        let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data ?? Data("{}".utf8), encoding: .utf8) ?? "{}"
    }

    public func startCompressionJson(
        requestJson: String,
        onProgress: @escaping (String) -> Void,
        completion: @escaping (String) -> Void
    ) throws -> MpNativeVideoCompressionHandle {
        let taskId = "native-video:\(UUID().uuidString)"
        let request = try NativeVideoCompressionRequest.parse(requestJson)
        let token = NativeCompressionCancellationToken()
        LightCompressorAdapter().start(
            taskId: taskId,
            request: request,
            token: token,
            onProgress: onProgress,
            completion: completion
        )
        return MpNativeVideoCompressionHandle(taskId: taskId) {
            token.cancel()
        }
    }
}
