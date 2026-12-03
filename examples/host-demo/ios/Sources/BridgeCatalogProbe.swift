#if MP_HOST_BRIDGE_UI_TEST
import Dimina
import Foundation
import MpSdk

/// Complements the real worker with checks of the same catalog through the Swift binding.
@MainActor
final class BridgeCatalogProbe {
    typealias Fields = [String: Any]

    enum Variant: String { case full, reduced }

    enum Failure: Error {
        case invalidFixture, unexpectedSuccess, mismatch(String)
    }

    static let mappedHost = "mphu_" + String(repeating: "A", count: 43)
    let variant: Variant
    private let catalog: Fields
    private let developer: URL?
    private var action: ((String, String) async throws -> Void)?

    /// Loads the same source fixture the runner injects into the Dimina worker.
    static func load() throws -> BridgeCatalogProbe? {
        let environment = ProcessInfo.processInfo.environment
        guard let name = environment["MP_HOST_BRIDGE_CATALOG"] else { return nil }
        guard let variant = Variant(rawValue: name), let file = environment["MP_HOST_BRIDGE_CATALOG_PATH"] else {
            throw Failure.invalidFixture
        }
        let developer = environment["MP_HOST_BRIDGE_CATALOG_TLS"].flatMap(URL.init(string:))
        if variant == .full {
            guard developer?.scheme == "https", developer?.host == "localhost", developer?.port != nil else {
                throw Failure.invalidFixture
            }
        }
        return try BridgeCatalogProbe(variant: variant, file: URL(fileURLWithPath: file), developer: developer)
    }

    /// Retains validated fixture inputs for one cold launch.
    private init(variant: Variant, file: URL, developer: URL?) throws {
        self.variant = variant
        self.developer = developer
        catalog = try Self.object(from: Data(contentsOf: file))
    }

    /// Registers the fixture transport before the container starts its worker.
    func install() {
        if variant == .full {
            DMPAppManager.sharedInstance().registerExtModule("MPBridgeCatalog", handler: phaseHandler())
        }
    }

    /// Verifies native admissions, binds this worker and installs the fixture-only phase callback.
    func start(sdk: MpSdk, launch: MpMiniProgramLaunch) async throws {
        let ticket = try launch.fixtureTicket()
        let app = launch.appId
        if variant == .reduced {
            try await reject("surface_disabled", "MPP2P.discover", sdk: sdk, app: app, ticket: ticket)
            return
        }
        try await reject("account_not_bound", "MPUpdate.watch", sdk: sdk, app: app, ticket: ticket)
        try await reject("unknown_event", "MPUpdate.unknown", sdk: sdk, app: app, ticket: ticket)
        try await rejectAlternate("capability_missing", "MPFile.upload", selector: "catalog_restricted", sdk: sdk, app: app)
        try await rejectAlternate("launch_info_unavailable", "MPUpdate.getLaunchInfo", selector: "catalog_legacy", sdk: sdk, app: app)
        try rejectInvalidListeners(sdk: sdk, app: app)

        let session = try await launch.bindApp(hostUserToken: Self.mappedHost)
        guard try session.userRef() == "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ" else { throw Failure.mismatch("userRef") }
        action = { [weak self] event, presented in
            guard let self, presented == ticket else { throw Failure.invalidFixture }
            switch event {
            case "MPBridgeCatalog.ready":
                try await self.checkHTTPS(sdk: sdk, app: app, ticket: ticket)
                try await self.attemptIm(session)
            case "MPBridgeCatalog.denied":
                try sdk.closeLaunchTicket(ticket: ticket, appId: app)
            case "MPBridgeCatalog.end":
                try await self.checkOverflow(sdk: sdk, app: app)
            default:
                throw Failure.invalidFixture
            }
        }
    }

    /// Receives only the fixture's phase messages and runs native work outside the worker callback.
    private nonisolated func phaseHandler() -> DMPExtModuleHandler {
        { [weak self] event, data, callback in
            let request = data.get("request") as? Fields
            let envelope = request?["__mp"] as? Fields
            let ticket = envelope?["ticket"] as? String
            let reply = CatalogReply(callback: callback)
            Task { @MainActor in
                do {
                    guard let action = self?.action, let ticket else { throw Failure.invalidFixture }
                    try await action(event, ticket)
                    reply.callback.onSuccess(DMPMap())
                } catch {
                    reply.callback.onFail(DMPMap(["errMsg": "catalog native phase failed"]))
                }
            }
            return nil
        }
    }

    /// Checks a native-only structured error against the corresponding shared failure object.
    private func reject(_ name: String, _ event: String, sdk: MpSdk, app: String, ticket: String) async throws {
        do {
            _ = try await invoke(event, sdk: sdk, app: app, ticket: ticket)
            throw Failure.unexpectedSuccess
        } catch BridgeCallError.Rejected(let failureJson) {
            let label = name == "unknown_event" ? "MPBridge.unknown" : event
            let expected = try failure(name, qualified: label)
            try Self.compare(expected, Self.object(from: Data(failureJson.utf8)), name)
        }
    }

    /// Prepares an independent ticket for a platform contract with a different launch policy.
    private func rejectAlternate(_ name: String, _ event: String, selector: String, sdk: MpSdk, app: String) async throws {
        guard let ticket = try await sdk.prepareLaunch(appId: selector).ticket else { throw Failure.invalidFixture }
        defer { try? sdk.closeLaunchTicket(ticket: ticket, appId: app) }
        try await reject(name, event, sdk: sdk, app: app, ticket: ticket)
    }

    /// Checks callback registration admission for every shared event stream.
    private func rejectInvalidListeners(sdk: MpSdk, app: String) throws {
        guard let modules = catalog["modules"] as? [Fields] else { throw Failure.invalidFixture }
        for module in modules where (module["events"] as? [Fields])?.contains(where: { $0["request"] is NSNull }) == true {
            guard let name = module["module"] as? String else { throw Failure.invalidFixture }
            do {
                try sdk.bridgeSubscribeWithDetails(module: name, ticket: "invalid", listener: CatalogPackets(), platformAppId: app).cancel()
                throw Failure.unexpectedSuccess
            } catch BridgeCallError.Rejected(let failureJson) {
                var expected = try failure("ticket_mismatch", qualified: "\(name).onEvent")
                expected["request_id"] = NSNull()
                try Self.compare(expected, Self.object(from: Data(failureJson.utf8)), "\(name).onEvent")
            }
        }
    }

    /// Verifies a production-shaped Bearer request against the approved loopback HTTPS endpoint.
    private func checkHTTPS(sdk: MpSdk, app: String, ticket: String) async throws {
        guard let developer, let modules = catalog["modules"] as? [Fields],
              let events = modules.first(where: { $0["module"] as? String == "MPRequest" })?["events"] as? [Fields],
              let expected = events.first(where: { $0["event"] as? String == "request" })?["success"] as? Fields else {
            throw Failure.invalidFixture
        }
        let result = try await invoke("MPRequest.request", sdk: sdk, app: app, ticket: ticket, fields: [
            "url": developer.appendingPathComponent("status").absoluteString, "method": "GET", "with_token": true,
        ])
        var normalized = result
        normalized["headers"] = (result["headers"] as? Fields ?? [:]).filter { $0.key == "content-type" }
        try Self.compare(expected, normalized, "MPRequest.request")
    }

    /// Fills the real backpressure queue before attaching, then checks its recovery snapshot.
    private func checkOverflow(sdk: MpSdk, app: String) async throws {
        guard let ticket = try await sdk.prepareLaunch(appId: app).ticket else { throw Failure.invalidFixture }
        defer { try? sdk.closeLaunchTicket(ticket: ticket, appId: app) }
        let session = try await sdk.bindApp(appId: app, options: BindOptions(launchTicket: ticket, hostUserToken: Self.mappedHost))
        let stalled = try await invoke("MPIM.watch", sdk: sdk, app: app, ticket: ticket)
        guard let sub = stalled["sub"] as? String else { throw Failure.mismatch("MPIM.watch") }
        for _ in 0..<256 { try await attemptIm(session) }
        let packets = CatalogPackets()
        let subscription = try sdk.bridgeSubscribeWithDetails(module: "MPIM", ticket: ticket, listener: packets, platformAppId: app)
        defer { subscription.cancel() }
        var iterator = packets.stream.makeAsyncIterator()
        var expected = try failure("event_overflow")
        expected["sub"] = sub
        guard let overflow = await iterator.next() else { throw Failure.mismatch("MPIM.overflow") }
        try Self.compare(expected, Self.object(from: Data(overflow.utf8)), "MPIM.overflow")
        _ = try await invoke("MPIM.unwatch", sdk: sdk, app: app, ticket: ticket, fields: ["sub": sub])
        let recovered = try await invoke("MPIM.watch", sdk: sdk, app: app, ticket: ticket)
        guard let id = recovered["sub"] as? String, let first = await iterator.next() else { throw Failure.mismatch("MPIM.recovery") }
        try Self.compare([
            "type": "event", "sub": id, "seq": 1, "payload": ["kind": "connection", "state": "offline"],
        ], Self.object(from: Data(first.utf8)), "MPIM.recovery")
    }

    /// Starts the genuine credential exchange and requires the fixture to deny it.
    private func attemptIm(_ session: AppSession) async throws {
        do {
            _ = try await session.im()
            throw Failure.unexpectedSuccess
        } catch SdkError.ApiError {
            // The real worker and backpressure probe verify the resulting bridge packets.
        }
    }

    /// Preserves the shared request envelope and requires object-shaped replies.
    private func invoke(_ event: String, sdk: MpSdk, app: String, ticket: String, fields: Fields = [:]) async throws -> Fields {
        guard var envelope = catalog["envelope"] as? Fields, let module = event.split(separator: ".").first else {
            throw Failure.invalidFixture
        }
        envelope["appId"] = app
        envelope["ticket"] = ticket
        var request = fields
        request["__mp"] = envelope
        let json = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
        let answer = try await sdk.bridgeInvokeWithDetails(module: String(module), event: event, dataJson: json, platformAppId: app)
        return try Self.object(from: Data(answer.utf8))
    }

    /// Copies the expected error and specializes the qualified event for this probe.
    private func failure(_ name: String, qualified: String? = nil) throws -> Fields {
        guard let failures = catalog["failures"] as? [Fields],
              var value = failures.first(where: { $0["name"] as? String == name })?["result"] as? Fields else {
            throw Failure.invalidFixture
        }
        if let qualified, let message = value["errMsg"] as? String, let suffix = message.range(of: ":fail") {
            value["errMsg"] = qualified + message[suffix.lowerBound...]
        }
        return value
    }

    /// Decodes one JSON object from the catalog or Swift FFI.
    private static func object(from bytes: Data) throws -> Fields {
        guard let result = try JSONSerialization.jsonObject(with: bytes) as? Fields else { throw Failure.invalidFixture }
        return result
    }

    /// Compares the full object with stable key ordering and no coerced values.
    private static func compare(_ expected: Fields, _ actual: Fields, _ field: String) throws {
        guard try JSONSerialization.data(withJSONObject: expected, options: .sortedKeys)
            == JSONSerialization.data(withJSONObject: actual, options: .sortedKeys) else { throw Failure.mismatch(field) }
    }
}

/// Answers the fixture's developer consent prompt using the SDK callback.
final class BridgeCatalogConsent: PlatformConsentUi {
    func showConsent(prompt: ConsentPrompt, completion: ConsentCallback) {
        let expected = prompt.appName == "Catalog fixture" && prompt.scopes.map(\.scope) == ["openid"]
        completion.complete(decision: expected ? .deny : .approve(grantedScopes: []))
    }
}

/// Transfers the fixture reply to MainActor, matching the production bridge callback.
private struct CatalogReply: @unchecked Sendable {
    let callback: DMPExtCallback
}

/// Exposes finite stream assertions to the async fixture without blocking the runtime.
private final class CatalogPackets: EventListener {
    private let channel = AsyncStream<String>.makeStream(bufferingPolicy: .bufferingOldest(2))
    var stream: AsyncStream<String> { channel.stream }

    func onEvent(eventJson: String) {
        channel.continuation.yield(eventJson)
    }
}
#endif
