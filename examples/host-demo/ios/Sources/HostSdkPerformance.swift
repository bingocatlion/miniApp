#if MP_HOST_IM_UI_TEST
import CoreFoundation
import Foundation
import MpSdk
import os

/// Measures the real demo SDK without placing credentials or message data into signposts.
@MainActor
enum HostSdkPerformance {
    private static let signposter = OSSignposter(subsystem: "co.mp.host-demo", category: "sdk-performance")

    /// Prepares one signed local host, then measures the first SDK build and 20 Store round trips.
    static func run(_ endpoint: String) async throws {
        let profile = try await HostImFixtureConfig.fetch(endpoint, requireImUserId: false)
        guard let base = URL(string: endpoint), let token = profile.hostUserToken else {
            throw HostDemoConfigurationError.invalidConfiguration
        }
        let storage = Foundation.FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? Foundation.FileManager.default.removeItem(at: storage) }
        let cold = MainRunLoopTurns()
        let start = DispatchTime.now().uptimeNanoseconds
        let sdk = try await measure("Cold SDK Build", turns: cold) {
            try await profile.makeSDK(storage: storage)
        }
        let coldBuildNs = DispatchTime.now().uptimeNanoseconds - start

        let work = MainRunLoopTurns()
        do {
            try await measure("Signed Bind and Store", turns: work) {
                for index in 0..<20 {
                    try await bindAndReadBack(sdk: sdk, appId: profile.appId, token: token, index: index)
                }
            }
        } catch {
            try? await sdk.shutdown()
            throw error
        }
        try await sdk.shutdown()

        let receipt: [String: UInt64] = [
            "bindStoreRounds": 20,
            "coldBuildNs": coldBuildNs,
            "coldMainSlices": cold.samples,
            "coldMainMaxNs": cold.maxNs,
            "workMainSlices": work.samples,
            "workMainMaxNs": work.maxNs,
        ]
        var request = URLRequest(url: base.appendingPathComponent("performance"))
        request.httpMethod = "POST"
        request.httpBody = try JSONEncoder().encode(receipt)
        let (_, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw URLError(.badServerResponse) }
    }

    /// Wraps the measured operation in an Instruments interval and observes its main run loop turns.
    private static func measure<Value>(
        _ name: StaticString, turns: MainRunLoopTurns, _ operation: @MainActor () async throws -> Value
    ) async rethrows -> Value {
        let interval = signposter.beginInterval(name, id: signposter.makeSignpostID())
        turns.start()
        defer {
            turns.stop()
            signposter.endInterval(name, interval)
        }
        return try await operation()
    }

    /// Checks a real bound application's SQLite write and read, then closes its launch ticket.
    private static func bindAndReadBack(sdk: MpSdk, appId: String, token: String, index: Int) async throws {
        let launch = try await sdk.prepareLaunch(appId: appId)
        guard launch.allowed, let ticket = launch.ticket else { throw URLError(.noPermissionsToReadFile) }
        defer { try? sdk.closeLaunchTicket(ticket: ticket, appId: appId) }
        let app = try await sdk.bindApp(appId: appId, options: BindOptions(launchTicket: ticket, hostUserToken: token))
        let store = try app.store()
        let key = "perf-\(index)"
        let value = Data([UInt8(index)])
        try await store.set(key: key, value: value, ttlSecs: nil)
        guard try await store.get(key: key) == value else { throw CocoaError(.fileReadCorruptFile) }
    }
}

/// Records uninterrupted main-loop work. Time spent waiting for asynchronous SDK work is excluded.
@MainActor
private final class MainRunLoopTurns {
    private(set) var samples: UInt64 = 0
    private(set) var maxNs: UInt64 = 0
    private var turnStart: UInt64?
    private var observer: CFRunLoopObserver?

    /// Starts with the remaining part of the current active turn and observes all subsequent turns.
    func start() {
        let activities: CFRunLoopActivity = [.entry, .afterWaiting, .beforeSources, .beforeWaiting, .exit]
        let observer = CFRunLoopObserverCreateWithHandler(nil, activities.rawValue, true, 0) { [weak self] _, activity in
            MainActor.assumeIsolated {
                guard let self else { return }
                if activity == .beforeWaiting || activity == .exit {
                    self.finishTurn()
                } else if self.turnStart == nil {
                    self.turnStart = DispatchTime.now().uptimeNanoseconds
                }
            }
        }
        self.observer = observer
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        turnStart = DispatchTime.now().uptimeNanoseconds
    }

    /// Records the current partial turn and removes the main-loop observer.
    func stop() {
        finishTurn()
        if let observer { CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes) }
        observer = nil
    }

    /// Samples the current active turn just before the run loop can sleep.
    private func finishTurn() {
        guard let turnStart else { return }
        samples += 1
        maxNs = max(maxNs, DispatchTime.now().uptimeNanoseconds - turnStart)
        self.turnStart = nil
    }
}
#endif
