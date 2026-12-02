import Foundation

/// Generates the time-ordered UUIDv7 keys accepted by host bridge and IM outbox.
enum UUIDv7 {
    /// Adds the UTC millisecond timestamp, UUID version and RFC variant to random bytes.
    static func new() -> String {
        var bytes = UUID().uuid
        let millis = UInt64(Date().timeIntervalSince1970 * 1_000)
        bytes.0 = UInt8(truncatingIfNeeded: millis >> 40)
        bytes.1 = UInt8(truncatingIfNeeded: millis >> 32)
        bytes.2 = UInt8(truncatingIfNeeded: millis >> 24)
        bytes.3 = UInt8(truncatingIfNeeded: millis >> 16)
        bytes.4 = UInt8(truncatingIfNeeded: millis >> 8)
        bytes.5 = UInt8(truncatingIfNeeded: millis)
        bytes.6 = (bytes.6 & 0x0f) | 0x70
        bytes.8 = (bytes.8 & 0x3f) | 0x80
        return UUID(uuid: bytes).uuidString.lowercased()
    }
}
