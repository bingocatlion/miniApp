import Foundation
import Security
#if canImport(MpSdk)
import MpSdk
#endif

/// Stores the SDK's opaque refresh record in the current app's device-only Keychain.
final class KeychainSecureCredentialStore: PlatformSecureCredentialStore {
    /// Returns a fresh copy or nil for an absent Keychain item.
    func readCredential(namespace: String) throws -> Data? {
        var query = address(namespace)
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
    func writeCredential(namespace: String, value: Data) throws {
        let query = address(namespace)
        let changes = [kSecValueData as String: value]
        switch SecItemUpdate(query as CFDictionary, changes as CFDictionary) {
        case errSecSuccess:
            return
        case errSecItemNotFound:
            var item = query
            item[kSecValueData as String] = value
            item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else {
                throw storeError()
            }
        default:
            throw storeError()
        }
    }

    /// Removes the addressed item and treats a missing record as already deleted.
    func deleteCredential(namespace: String) throws {
        switch SecItemDelete(address(namespace) as CFDictionary) {
        case errSecSuccess, errSecItemNotFound:
            return
        default:
            throw storeError()
        }
    }

    /// Scopes the item to this app's default access group and the exact SDK namespace.
    private func address(_ namespace: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "co.mp.sdk.app-refresh",
            kSecAttrAccount as String: namespace,
            kSecAttrSynchronizable as String: false,
        ]
    }

    /// Returns a stable error without exposing query contents or OS details.
    private func storeError() -> SdkError {
        .StorageError(message: "iOS secure credential storage failed")
    }
}
