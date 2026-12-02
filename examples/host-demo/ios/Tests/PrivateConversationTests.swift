/// Contract checks that operate on decimal wire IDs without any SDK or simulator setup.
@main
struct PrivateConversationTests {
    /// Confirms IDs above the safe JavaScript integer range are ordered exactly.
    static func main() throws {
        let conversation = try PrivateConversation(local: "9223372036854775807", peer: "9007199254740993")
        let reverse = try PrivateConversation(local: "9007199254740993", peer: "9223372036854775807")
        guard conversation.reference == "dm:9007199254740993:9223372036854775807",
              conversation == reverse else {
            throw Failure.unexpectedReference
        }
        for invalid in ["", "0", "-2", "+2", "02", "1", "9223372036854775808"] {
            do {
                _ = try PrivateConversation(local: "1", peer: invalid)
                throw Failure.invalidAccountAccepted
            } catch ConversationError.invalidAccount {
                continue
            }
        }
    }

    private enum Failure: Error {
        case unexpectedReference
        case invalidAccountAccepted
    }
}
