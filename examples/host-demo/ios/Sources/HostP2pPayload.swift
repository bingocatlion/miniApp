import Foundation

enum HostP2pPayloadError: Error { case invalidBase64 }

enum HostP2pPayload {
    static let byteLimit = 64 * 1024

    /// Decodes canonical padded Base64 while preserving every opaque payload byte.
    static func decode(_ input: String) throws -> Data {
        let value = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, value.utf8.count <= 4 * ((byteLimit + 2) / 3),
              let data = Data(base64Encoded: value), validSize(data), data.base64EncodedString() == value else {
            throw HostP2pPayloadError.invalidBase64
        }
        return data
    }

    /// Applies the underlying SDK's payload range to decoded or fixture bytes.
    static func validSize(_ data: Data) -> Bool {
        !data.isEmpty && data.count <= byteLimit
    }
}
