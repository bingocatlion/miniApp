import Foundation
import Security

/// Stores SDK records in the current app's device-only Keychain.
public final class KeychainSecureStorage: SecureStorage, PlatformSecureCredentialStore {
    private static let grantsKey = "grants"

    /// Uses the current app's default Keychain access group.
    public init() {}

    /// Reads the original refresh slot when the host uses the compatibility port.
    public func readCredential(namespace: String) throws -> Data? {
        try get(namespace: namespace, key: Self.grantsKey)
    }

    /// Updates the same refresh slot used by the keyed port.
    public func writeCredential(namespace: String, value: Data) throws {
        try put(namespace: namespace, key: Self.grantsKey, value: value)
    }

    /// Deletes the original refresh slot without touching other keys.
    public func deleteCredential(namespace: String) throws {
        try delete(namespace: namespace, key: Self.grantsKey)
    }

    /// Returns a fresh copy or nil for an absent Keychain item.
    public func get(namespace: String, key: String) throws -> Data? {
        var query = address(namespace, key)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        switch SecItemCopyMatching(query as CFDictionary, &item) {
        case errSecItemNotFound:
            return nil
        case errSecSuccess:
            guard let bytes = item as? Data else { throw storeError() }
            return bytes
        default:
            throw storeError()
        }
    }

    /// Updates the existing item in place. An absent item is inserted with device-only access.
    public func put(namespace: String, key: String, value: Data) throws {
        let query = address(namespace, key)
        let changes = [kSecValueData as String: value]
        switch SecItemUpdate(query as CFDictionary, changes as CFDictionary) {
        case errSecSuccess:
            return
        case errSecItemNotFound:
            var item = query
            item[kSecValueData as String] = value
            item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            switch SecItemAdd(item as CFDictionary, nil) {
            case errSecSuccess:
                return
            case errSecDuplicateItem:
                guard SecItemUpdate(query as CFDictionary, changes as CFDictionary) == errSecSuccess else {
                    throw storeError()
                }
            default:
                throw storeError()
            }
        default:
            throw storeError()
        }
    }

    /// Removes the addressed item and treats a missing record as already deleted.
    public func delete(namespace: String, key: String) throws {
        switch SecItemDelete(address(namespace, key) as CFDictionary) {
        case errSecSuccess, errSecItemNotFound:
            return
        default:
            throw storeError()
        }
    }

    /// Preserves the released grants address and stores other names in a separate service.
    private func address(_ namespace: String, _ key: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: key == Self.grantsKey ? "co.mp.sdk.app-refresh" : "co.mp.sdk.secure-storage.\(key)",
            kSecAttrAccount as String: namespace,
            kSecAttrSynchronizable as String: false,
        ]
    }

    /// Returns a stable error without exposing query contents or OS details.
    private func storeError() -> SdkError {
        .StorageError(failure: PlatformRequestFailure(
            code: 9020,
            errorKey: "sdk.storage_error",
            displayMessage: "iOS secure credential storage failed",
            requestId: nil,
            retryable: false,
            detailsJson: nil,
            retryClass: "R0"
        ))
    }
}
