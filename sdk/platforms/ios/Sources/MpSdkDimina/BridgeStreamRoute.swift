import Dimina
import Foundation
import MpSdk

/// Makes one launch ticket addressable by DiminaKit's metadata-free listener API.
final class BridgeStreamRoute {
    private struct Launch {
        let sdkId: ObjectIdentifier
        let ticket: String
        let appId: String
    }

    private final class Registry: @unchecked Sendable {
        private let lock = NSLock()
        private var launches: [String: Launch] = [:]

        /// Stores only the host-issued route and the authority it represents.
        func insert(_ launch: Launch, for identifier: String) {
            lock.withLock { launches[identifier] = launch }
        }

        /// Resolves a route without falling back to another live launch.
        func get(_ identifier: String) -> Launch? {
            lock.withLock { launches[identifier] }
        }

        /// Revokes future callback registrations for this launch.
        func remove(_ identifier: String) {
            _ = lock.withLock { launches.removeValue(forKey: identifier) }
        }
    }

    private static let registry = Registry()
    private static let prefix = "onEvent_"
    let identifier = UUID().uuidString.lowercased()

    /// Associates the route with the exact native SDK instance and launch ticket.
    init(sdk: MpSdk, ticket: String, appId: String) {
        Self.registry.insert(Launch(sdkId: ObjectIdentifier(sdk), ticket: ticket, appId: appId), for: identifier)
    }

    deinit { close() }

    /// Removes the route when the host closes or abandons its presentation.
    func close() {
        Self.registry.remove(identifier)
    }

    /// Identifies listener events before the ordinary one-shot dispatcher handles them.
    static func isListener(_ event: String) -> Bool {
        event == "onEvent" || event.hasPrefix(prefix)
    }

    /// Connects a valid route to the core's existing per-ticket module subscription.
    static func subscribe(
        module: String, event: String, sdk: MpSdk, callback: DMPExtCallback
    ) -> (() -> Void)? {
        guard event.hasPrefix(prefix), event.utf8.count == prefix.utf8.count + 36,
              let launch = registry.get(String(event.dropFirst(prefix.count))),
              launch.sdkId == ObjectIdentifier(sdk) else { return nil }
        let listener = StreamRelay(callback: callback)
        guard let subscription = try? sdk.bridgeSubscribeWithDetails(
            module: module, ticket: launch.ticket, listener: listener, platformAppId: launch.appId
        ) else { return nil }
        return {
            listener.stop()
            subscription.cancel()
        }
    }
}

/// Delivers the FFI's ordered packets on the UI thread until Dimina cancels the listener.
private final class StreamRelay: EventListener, @unchecked Sendable {
    private let callback: DMPExtCallback
    private let lock = NSLock()
    private var active = true

    /// Retains the callback Dimina assigned to this engine.
    init(callback: DMPExtCallback) {
        self.callback = callback
    }

    /// Queues packets in the same order the FFI listener receives them.
    func onEvent(eventJson: String) {
        DispatchQueue.main.async { [weak self] in
            guard let self, self.lock.withLock({ self.active }),
                  let value = try? JSONSerialization.jsonObject(with: Data(eventJson.utf8)),
                  let dictionary = value as? [String: Any] else { return }
            self.callback.onSuccess(DMPMap(dictionary))
        }
    }

    /// Discards packets queued for a callback Dimina has already retired.
    func stop() {
        lock.withLock { active = false }
    }
}
