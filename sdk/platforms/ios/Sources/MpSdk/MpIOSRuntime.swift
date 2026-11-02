import Foundation

public struct MpIOSRuntimeStatus: Equatable {
    public let initialized: Bool
    public let alreadyInitialized: Bool
    public let hasLocalNetworkUsageDescription: Bool
    public let hasBonjourService: Bool
    public let error: String?

    public var isReadyForLanDiscovery: Bool {
        initialized && hasLocalNetworkUsageDescription && hasBonjourService && error == nil
    }
}

public enum MpIOSRuntime {
    private static var initialized = false
    private static let bonjourService = "_mp-p2p._udp"

    public static func initialize(bundle: Bundle = .main) -> MpIOSRuntimeStatus {
        let plist = bundle.infoDictionary ?? [:]
        let status = evaluate(infoDictionary: plist, alreadyInitialized: initialized)
        initialized = true
        return status
    }

    public static func evaluate(
        infoDictionary: [String: Any],
        alreadyInitialized: Bool = false
    ) -> MpIOSRuntimeStatus {
        let localNetworkUsage = (infoDictionary["NSLocalNetworkUsageDescription"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let services = infoDictionary["NSBonjourServices"] as? [String] ?? []
        let hasLocalNetworkUsageDescription = !(localNetworkUsage?.isEmpty ?? true)
        let hasBonjourService = services.contains(bonjourService)
        let missing = [
            hasLocalNetworkUsageDescription ? nil : "NSLocalNetworkUsageDescription",
            hasBonjourService ? nil : "NSBonjourServices=\(bonjourService)",
        ].compactMap { $0 }
        let error = missing.isEmpty ? nil : "Missing \(missing.joined(separator: ", "))"

        return MpIOSRuntimeStatus(
            initialized: true,
            alreadyInitialized: alreadyInitialized,
            hasLocalNetworkUsageDescription: hasLocalNetworkUsageDescription,
            hasBonjourService: hasBonjourService,
            error: error
        )
    }
}
