import Foundation

/// Verifies the same opaque Base64 contract on every native demo host.
@main
struct HostP2pPayloadTests {
    /// Accepts only canonical standard Base64 representing 1 through 64 KiB.
    static func main() throws {
        let sample = Data(repeating: 0x6e, count: 1024)
        let input = " \n" + sample.base64EncodedString() + "\t "
        guard try HostP2pPayload.decode(input) == sample else { throw Failure.changedBytes }
        let max = Data(repeating: 0x71, count: 64 * 1024)
        guard try HostP2pPayload.decode(max.base64EncodedString()) == max else { throw Failure.changedBytes }
        for invalid in ["", "TQ", "TR==", "TQ==\nTQ==", "__8=", "😀", Data(repeating: 0, count: max.count + 1).base64EncodedString()] {
            do {
                _ = try HostP2pPayload.decode(invalid)
                throw Failure.invalidInputAccepted
            } catch HostP2pPayloadError.invalidBase64 {
                continue
            }
        }
    }

    private enum Failure: Error {
        case changedBytes
        case invalidInputAccepted
    }
}
