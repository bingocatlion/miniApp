import Foundation

public enum NativeVideoCompressionQuality: String, Codable, Equatable {
    case veryHigh = "very_high"
    case high
    case medium
    case low
    case veryLow = "very_low"
}

public enum NativeVideoResolutionPreset: String, Codable, Equatable {
    case p240 = "240p"
    case p360 = "360p"
    case p480 = "480p"
    case p720 = "720p"
    case p1080 = "1080p"

    public var maxWidth: Int {
        switch self {
        case .p240:
            return 426
        case .p360:
            return 640
        case .p480:
            return 854
        case .p720:
            return 1280
        case .p1080:
            return 1920
        }
    }

    public var maxHeight: Int {
        switch self {
        case .p240:
            return 240
        case .p360:
            return 360
        case .p480:
            return 480
        case .p720:
            return 720
        case .p1080:
            return 1080
        }
    }
}

public enum NativeVideoCompressionSizing {
    public static func targetSize(for options: NativeVideoCompressionOptions) -> CGSize? {
        if options.keepOriginalResolution {
            return nil
        }
        if let width = options.maxWidth, let height = options.maxHeight {
            return CGSize(width: width, height: height)
        }
        if let width = options.maxWidth {
            return CGSize(width: width, height: Int.max)
        }
        if let height = options.maxHeight {
            return CGSize(width: Int.max, height: height)
        }
        if let preset = options.resolutionPreset {
            return CGSize(width: preset.maxWidth, height: preset.maxHeight)
        }
        return nil
    }
}

public enum NativeVideoCompressionSkipReason: String, Codable, Equatable {
    case sourceQualityBelowTarget = "source_quality_below_target"
}

public enum NativeVideoCompressionSkipDecision: Equatable {
    case encode
    case copySource(reason: NativeVideoCompressionSkipReason)
}

public enum NativeVideoCompressionQualityPolicy {
    public static func targetBitrate(for quality: NativeVideoCompressionQuality) -> Int {
        switch quality {
        case .veryHigh:
            return 8_000_000
        case .high:
            return 5_000_000
        case .medium:
            return 2_500_000
        case .low:
            return 1_200_000
        case .veryLow:
            return 600_000
        }
    }

    public static func skipDecision(
        sourceBitrate: Int?,
        sourceWidth: Int?,
        sourceHeight: Int?,
        options: NativeVideoCompressionOptions
    ) -> NativeVideoCompressionSkipDecision {
        guard options.isMinBitrateCheckEnabled else {
            return .encode
        }
        if let targetSize = NativeVideoCompressionSizing.targetSize(for: options),
           let sourceWidth,
           let sourceHeight,
           sourceWidth <= Int(targetSize.width),
           sourceHeight <= Int(targetSize.height) {
            return .copySource(reason: .sourceQualityBelowTarget)
        }
        let targetBitrate = options.videoBitrateMbps.map { $0 * 1_000_000 }
            ?? targetBitrate(for: options.quality)
        if let sourceBitrate, sourceBitrate <= targetBitrate {
            return .copySource(reason: .sourceQualityBelowTarget)
        }
        return .encode
    }
}

public struct NativeVideoCompressionInput: Codable, Equatable {
    public let kind: String
    public let localPath: String?
    public let uri: String?

    enum CodingKeys: String, CodingKey {
        case kind
        case localPath = "local_path"
        case uri
    }
}

public struct NativeVideoCompressionOutput: Codable, Equatable {
    public let kind: String
    public let localPath: String?
    public let fileName: String?

    enum CodingKeys: String, CodingKey {
        case kind
        case localPath = "local_path"
        case fileName = "file_name"
    }
}

public struct NativeVideoCompressionOptions: Codable, Equatable {
    public let quality: NativeVideoCompressionQuality
    public let isMinBitrateCheckEnabled: Bool
    public let videoBitrateMbps: Int?
    public let disableAudio: Bool
    public let keepOriginalResolution: Bool
    public let maxWidth: Int?
    public let maxHeight: Int?
    public let resolutionPreset: NativeVideoResolutionPreset?
    public let outputContainer: String

    enum CodingKeys: String, CodingKey {
        case quality
        case isMinBitrateCheckEnabled = "is_min_bitrate_check_enabled"
        case videoBitrateMbps = "video_bitrate_mbps"
        case disableAudio = "disable_audio"
        case keepOriginalResolution = "keep_original_resolution"
        case maxWidth = "max_width"
        case maxHeight = "max_height"
        case resolutionPreset = "resolution_preset"
        case outputContainer = "output_container"
    }

    public init(
        quality: NativeVideoCompressionQuality = .medium,
        isMinBitrateCheckEnabled: Bool = true,
        videoBitrateMbps: Int? = nil,
        disableAudio: Bool = false,
        keepOriginalResolution: Bool = false,
        maxWidth: Int? = nil,
        maxHeight: Int? = nil,
        resolutionPreset: NativeVideoResolutionPreset? = nil,
        outputContainer: String = "mp4"
    ) {
        self.quality = quality
        self.isMinBitrateCheckEnabled = isMinBitrateCheckEnabled
        self.videoBitrateMbps = videoBitrateMbps
        self.disableAudio = disableAudio
        self.keepOriginalResolution = keepOriginalResolution
        self.maxWidth = maxWidth
        self.maxHeight = maxHeight
        self.resolutionPreset = resolutionPreset
        self.outputContainer = outputContainer
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.quality = try container.decodeIfPresent(NativeVideoCompressionQuality.self, forKey: .quality) ?? .medium
        self.isMinBitrateCheckEnabled = try container.decodeIfPresent(Bool.self, forKey: .isMinBitrateCheckEnabled) ?? true
        self.videoBitrateMbps = try container.decodeIfPresent(Int.self, forKey: .videoBitrateMbps)
        self.disableAudio = try container.decodeIfPresent(Bool.self, forKey: .disableAudio) ?? false
        self.keepOriginalResolution = try container.decodeIfPresent(Bool.self, forKey: .keepOriginalResolution) ?? false
        self.maxWidth = try container.decodeIfPresent(Int.self, forKey: .maxWidth)
        self.maxHeight = try container.decodeIfPresent(Int.self, forKey: .maxHeight)
        self.resolutionPreset = try container.decodeIfPresent(NativeVideoResolutionPreset.self, forKey: .resolutionPreset)
        self.outputContainer = try container.decodeIfPresent(String.self, forKey: .outputContainer) ?? "mp4"
    }
}

public struct NativeVideoCompressionRequest: Codable, Equatable {
    public let input: NativeVideoCompressionInput
    public let output: NativeVideoCompressionOutput
    public let options: NativeVideoCompressionOptions

    public static func parse(_ json: String) throws -> NativeVideoCompressionRequest {
        let data = Data(json.utf8)
        return try JSONDecoder().decode(NativeVideoCompressionRequest.self, from: data)
    }
}

public enum NativeVideoCompressionStatus: String, Codable, Equatable {
    case running
    case completed
    case failed
    case cancelled
}

public struct NativeVideoCompressionResult: Codable, Equatable {
    public let engine: String
    public let platform: String
    public let status: NativeVideoCompressionStatus
    public let taskId: String?
    public let inputPath: String?
    public let outputPath: String?
    public let outputSize: UInt64?
    public let quality: NativeVideoCompressionQuality?
    public let durationMs: UInt64?
    public let width: Int?
    public let height: Int?
    public let videoCodec: String?
    public let audioCopied: Bool?
    public let sourceCopied: Bool?
    public let skippedReencode: Bool?
    public let skipReason: NativeVideoCompressionSkipReason?
    public let errorCode: String?
    public let message: String?

    enum CodingKeys: String, CodingKey {
        case engine
        case platform
        case status
        case taskId = "task_id"
        case inputPath = "input_path"
        case outputPath = "output_path"
        case outputSize = "output_size"
        case quality
        case durationMs = "duration_ms"
        case width
        case height
        case videoCodec = "video_codec"
        case audioCopied = "audio_copied"
        case sourceCopied = "source_copied"
        case skippedReencode = "skipped_reencode"
        case skipReason = "skip_reason"
        case errorCode = "error_code"
        case message
    }

    public func toJson() -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(self) else {
            return #"{"engine":"native-light-compressor","platform":"ios","status":"failed","error_code":"encoding_failed"}"#
        }
        return String(data: data, encoding: .utf8) ?? "{}"
    }
}
