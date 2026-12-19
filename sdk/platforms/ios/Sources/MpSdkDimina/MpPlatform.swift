import Dimina
import Foundation
import MpSdk
import OSLog

/// Mounts a native SDK on DiminaKit's global extension registry.
@MainActor
public enum MpPlatform {
    /// Launch transport marker consumed by the mini-program SDK.
    public static let launchTransport = "dimina-ios"

    /// Builds the real native SDK and installs its compiled extension modules.
    public static func initialize(config: MpConfig, signer: PlatformDeviceSigner) async throws -> MpSdk {
        try await initialize(config: config, signer: signer, consent: nil)
    }

    /// Installs the host's trusted consent presenter before processing developer authorization.
    public static func initialize(
        config: MpConfig, signer: PlatformDeviceSigner, consent: PlatformConsentUi?
    ) async throws -> MpSdk {
        try await initialize(config: config, signer: signer, consent: consent, pathResolver: nil)
    }

    /// Installs the Dimina sandbox mapping and native encoder before starting the SDK.
    public static func initialize(
        config: MpConfig, signer: PlatformDeviceSigner, consent: PlatformConsentUi?,
        pathResolver: VirtualPathResolver?
    ) async throws -> MpSdk {
        let builder = try MpSdkBuilder(config: config, signer: signer)
        if let consent { try builder.setConsentUi(ui: consent) }
        if let pathResolver {
            try builder.setPathResolver(resolver: pathResolver)
            try builder.setMediaProcessor(processor: MpIOSPlatformMediaProcessor())
            try builder.setMediaCompositionProcessor(processor: MpIOSPlatformMediaCompositionProcessor())
        }
        let sdk = try await builder.build()
        do {
            try registerExtModules(sdk: sdk)
        } catch {
            try? await sdk.shutdown()
            throw error
        }
        return sdk
    }

    /// Registers only the modules advertised by this native build. Retain the SDK in the host.
    public static func registerExtModules(sdk: MpSdk) throws {
        let source = Data(try sdk.readinessJson().utf8)
        let readiness = try JSONDecoder().decode(BridgeReadiness.self, from: source)
        for module in readiness.modules {
            DMPAppManager.sharedInstance().registerExtModule(module, handler: bridgeHandler(module: module, sdk: sdk))
        }
    }

    private struct BridgeReadiness: Decodable {
        let modules: [String]
    }

    /// Captures a weak SDK so a global registration cannot keep a stopped host alive.
    nonisolated private static func bridgeHandler(module: String, sdk: MpSdk) -> DMPExtModuleHandler {
        { [weak sdk] event, data, callback in
            if BridgeStreamRoute.isListener(event) {
                guard let sdk else { return nil }
                return BridgeStreamRoute.subscribe(module: module, event: event, sdk: sdk, callback: callback)
            }
            #if MP_HOST_BRIDGE_PERF_TEST
            let startedAt = BridgePerformanceProbe.shared.begin(module: module, event: event)
            defer {
                if let startedAt { BridgePerformanceProbe.shared.finish(startedAt: startedAt) }
            }
            #endif
            let reply = BridgeReply(callback: callback)
            let request = requestJSON(data)
            Task.detached { [weak sdk] in
                let result: Result<String, BridgeCallError>?
                if let sdk {
                    do {
                        // Dimina 1.8.0's global handler supplies no caller container identity.
                        result = .success(try await sdk.bridgeInvokeWithDetails(
                            module: module, event: event, dataJson: request, platformAppId: nil
                        ))
                    } catch let error as BridgeCallError {
                        result = .failure(error)
                    } catch {
                        result = nil
                    }
                } else {
                    result = nil
                }
                #if MP_HOST_BRIDGE_PERF_TEST
                await reply.finishMeasured(result, sample: startedAt != nil)
                #else
                await reply.finish(result)
                #endif
            }
            return nil
        }
    }

    /// DMPMap v1.8.0 exposes keyed access. The launcher selects the named request wrapper.
    nonisolated private static func requestJSON(_ data: DMPMap) -> String {
        guard let request = data.get("request") else { return "{}" }
        guard let dictionary = request as? [String: Any],
              JSONSerialization.isValidJSONObject(dictionary),
              let json = try? JSONSerialization.data(withJSONObject: dictionary) else { return "null" }
        return String(decoding: json, as: UTF8.self)
    }
}

/// DiminaKit callbacks cross the SDK worker boundary and are invoked only on MainActor.
private struct BridgeReply: @unchecked Sendable {
    let callback: DMPExtCallback

    /// Preserves the native structured failure and converts JSON objects with public DMPMap APIs.
    @MainActor
    func finish(_ result: Result<String, BridgeCallError>?) {
        switch result {
        case .success(let json):
            if let map = Self.map(json) {
                callback.onSuccess(map)
                return
            }
        case .failure(.Rejected(let failureJson)):
            if let map = Self.map(failureJson) {
                callback.onFail(map)
                return
            }
        default:
            break
        }

        Logger(subsystem: "co.mp.sdk", category: "dimina-bridge").debug("Dimina bridge callback unavailable")
        callback.onFail(DMPMap([
            "code": 1000, "errCode": 1000, "errMsg": "MPBridge:fail",
            "error_key": "error.general", "retryable": false,
        ]))
    }

    #if MP_HOST_BRIDGE_PERF_TEST
    /// Times the native reply's synchronous MainActor work, excluding SDK and actor wait time.
    @MainActor
    func finishMeasured(_ result: Result<String, BridgeCallError>?, sample: Bool) {
        guard sample else { return finish(result) }
        let startedAt = DispatchTime.now().uptimeNanoseconds
        finish(result)
        BridgePerformanceProbe.shared.finish(startedAt: startedAt, isReply: true)
    }
    #endif

    /// Accepts only object-shaped bridge replies.
    private static func map(_ json: String) -> DMPMap? {
        guard let value = try? JSONSerialization.jsonObject(with: Data(json.utf8)),
              let dictionary = value as? [String: Any] else { return nil }
        return DMPMap(dictionary)
    }
}
