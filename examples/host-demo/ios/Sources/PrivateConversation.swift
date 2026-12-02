/// A canonical Wire2 private conversation preserving the entire signed 64-bit ID range.
struct PrivateConversation: Equatable {
    let reference: String

    /// Build the reference from two distinct positive IM account IDs.
    init(local: String, peer: String) throws {
        guard let localID = Int64(local), let peerID = Int64(peer),
              localID > 0, peerID > 0, localID != peerID,
              String(localID) == local, String(peerID) == peer else {
            throw ConversationError.invalidAccount
        }
        reference = "dm:\(min(localID, peerID)):\(max(localID, peerID))"
    }
}

enum ConversationError: Error {
    case invalidAccount
}
