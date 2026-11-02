import Foundation

public enum NativeVideoThumbnailFormat: String, Codable, Equatable {
    case jpg
    case png

    public var mimeType: String {
        switch self {
        case .jpg:
            return "image/jpeg"
        case .png:
            return "image/png"
        }
    }

    public var fileExtension: String {
        rawValue
    }
}

public struct NativeVideoThumbnailOptions: Codable, Equatable {
    public let format: NativeVideoThumbnailFormat
    public let quality: Int
    public let timeMs: Int64

    enum CodingKeys: String, CodingKey {
        case format
        case coverFormat = "cover_format"
        case quality
        case coverQuality = "cover_quality"
        case timeMs = "time_ms"
        case coverTimeMs = "cover_time_ms"
    }

    public var clampedQuality: Int {
        min(100, max(1, quality))
    }

    public init(format: NativeVideoThumbnailFormat = .jpg, quality: Int = 80, timeMs: Int64 = 0) {
        self.format = format
        self.quality = quality
        self.timeMs = timeMs
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.format = try container.decodeIfPresent(NativeVideoThumbnailFormat.self, forKey: .format)
            ?? container.decodeIfPresent(NativeVideoThumbnailFormat.self, forKey: .coverFormat)
            ?? .jpg
        self.quality = try container.decodeIfPresent(Int.self, forKey: .quality)
            ?? container.decodeIfPresent(Int.self, forKey: .coverQuality)
            ?? 80
        self.timeMs = try container.decodeIfPresent(Int64.self, forKey: .timeMs)
            ?? container.decodeIfPresent(Int64.self, forKey: .coverTimeMs)
            ?? 0
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(format, forKey: .format)
        try container.encode(quality, forKey: .quality)
        try container.encode(timeMs, forKey: .timeMs)
    }
}

public struct NativeVideoThumbnailRequest: Codable, Equatable {
    public let input: NativeVideoCompressionInput
    public let output: NativeVideoCompressionOutput
    public let options: NativeVideoThumbnailOptions

    public static func parse(_ json: String) throws -> NativeVideoThumbnailRequest {
        let data = Data(json.utf8)
        return try JSONDecoder().decode(NativeVideoThumbnailRequest.self, from: data)
    }
}

public struct NativeVideoThumbnailResult: Codable, Equatable {
    public let engine: String
    public let platform: String
    public let status: NativeVideoCompressionStatus
    public let inputPath: String?
    public let outputPath: String?
    public let outputSize: UInt64?
    public let width: Int?
    public let height: Int?
    public let mimeType: String?
    public let format: NativeVideoThumbnailFormat?
    public let quality: Int?
    public let timeMs: Int64?
    public let errorCode: String?
    public let message: String?

    enum CodingKeys: String, CodingKey {
        case engine
        case platform
        case status
        case inputPath = "input_path"
        case outputPath = "output_path"
        case outputSize = "output_size"
        case width
        case height
        case mimeType = "mime_type"
        case format
        case quality
        case timeMs = "time_ms"
        case errorCode = "error_code"
        case message
    }

    public init(
        engine: String = "native-thumbnail",
        platform: String = "ios",
        status: NativeVideoCompressionStatus,
        inputPath: String? = nil,
        outputPath: String? = nil,
        outputSize: UInt64? = nil,
        width: Int? = nil,
        height: Int? = nil,
        mimeType: String? = nil,
        format: NativeVideoThumbnailFormat? = nil,
        quality: Int? = nil,
        timeMs: Int64? = nil,
        errorCode: String? = nil,
        message: String? = nil
    ) {
        self.engine = engine
        self.platform = platform
        self.status = status
        self.inputPath = inputPath
        self.outputPath = outputPath
        self.outputSize = outputSize
        self.width = width
        self.height = height
        self.mimeType = mimeType
        self.format = format
        self.quality = quality
        self.timeMs = timeMs
        self.errorCode = errorCode
        self.message = message
    }

    public func toJson() -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(self) else {
            return #"{"engine":"native-thumbnail","platform":"ios","status":"failed","error_code":"encoding_failed"}"#
        }
        return String(data: data, encoding: .utf8) ?? "{}"
    }
}
