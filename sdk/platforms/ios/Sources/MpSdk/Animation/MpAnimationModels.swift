import CoreGraphics
import Foundation

public struct MpAnimationMetadata: Equatable {
    public let assetId: String
    public let format: String
    public let width: Int
    public let height: Int
    public let frameCount: Int
    public let frameRate: Double
    public let durationMs: UInt64

    static func fromJson(_ json: String) throws -> MpAnimationMetadata {
        let object = try MpAnimationJson.object(json)
        return MpAnimationMetadata(
            assetId: try MpAnimationJson.string(object, "asset_id"),
            format: try MpAnimationJson.string(object, "format"),
            width: try MpAnimationJson.int(object, "width"),
            height: try MpAnimationJson.int(object, "height"),
            frameCount: try MpAnimationJson.int(object, "frame_count"),
            frameRate: try MpAnimationJson.double(object, "frame_rate"),
            durationMs: UInt64(try MpAnimationJson.int(object, "duration_ms"))
        )
    }
}

struct MpAnimationFrame {
    let image: CGImage
    let frameIndex: Int
}

enum MpAnimationPlayerError: LocalizedError {
    case invalidJson(String)
    case missingField(String)
    case invalidFrameBytes(width: Int, height: Int, count: Int)
    case imageCreationFailed
    case playerNotLoaded

    var errorDescription: String? {
        switch self {
        case let .invalidJson(message):
            return "Invalid animation JSON: \(message)"
        case let .missingField(field):
            return "Animation JSON missing field: \(field)"
        case let .invalidFrameBytes(width, height, count):
            return "Invalid animation frame bytes: \(width)x\(height), count=\(count)"
        case .imageCreationFailed:
            return "Failed to create animation frame image"
        case .playerNotLoaded:
            return "Animation player is not loaded"
        }
    }
}

enum MpAnimationJson {
    static func object(_ json: String) throws -> [String: Any] {
        guard let object = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else {
            throw MpAnimationPlayerError.invalidJson("expected object")
        }
        return object
    }

    static func objectArray(_ json: String) throws -> [[String: Any]] {
        guard let array = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [[String: Any]] else {
            throw MpAnimationPlayerError.invalidJson("expected object array")
        }
        return array
    }

    static func string(_ object: [String: Any], _ key: String) throws -> String {
        guard let value = object[key] as? String else {
            throw MpAnimationPlayerError.missingField(key)
        }
        return value
    }

    static func int(_ object: [String: Any], _ key: String) throws -> Int {
        if let value = object[key] as? Int {
            return value
        }
        if let value = object[key] as? NSNumber {
            return value.intValue
        }
        throw MpAnimationPlayerError.missingField(key)
    }

    static func double(_ object: [String: Any], _ key: String) throws -> Double {
        if let value = object[key] as? Double {
            return value
        }
        if let value = object[key] as? NSNumber {
            return value.doubleValue
        }
        throw MpAnimationPlayerError.missingField(key)
    }

    static func bytes(_ object: [String: Any], _ key: String) throws -> [UInt8] {
        guard let raw = object[key] as? [Any] else {
            throw MpAnimationPlayerError.missingField(key)
        }
        return raw.compactMap { item in
            if let value = item as? UInt8 {
                return value
            }
            if let value = item as? NSNumber {
                return UInt8(clamping: value.intValue)
            }
            if let value = item as? Int {
                return UInt8(clamping: value)
            }
            return nil
        }
    }

    static func stringArray(_ object: [String: Any], _ key: String) throws -> [String] {
        guard let raw = object[key] as? [Any] else {
            throw MpAnimationPlayerError.missingField(key)
        }
        return raw.compactMap { $0 as? String }
    }

    static func bool(_ object: [String: Any], _ key: String, defaultValue: Bool) -> Bool {
        if let value = object[key] as? Bool {
            return value
        }
        if let value = object[key] as? NSNumber {
            return value.boolValue
        }
        return defaultValue
    }

    static func optionalString(_ object: [String: Any], _ key: String) -> String? {
        if object[key] is NSNull {
            return nil
        }
        return object[key] as? String
    }
}
