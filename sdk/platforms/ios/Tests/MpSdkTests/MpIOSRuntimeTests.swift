import XCTest
@testable import MpSdk

final class MpIOSRuntimeTests: XCTestCase {
    func testRuntimeIsReadyWhenLocalNetworkAndBonjourAreDeclared() {
        let status = MpIOSRuntime.evaluate(infoDictionary: [
            "NSLocalNetworkUsageDescription": "Discover nearby Mp P2P devices.",
            "NSBonjourServices": ["_mp-p2p._udp"],
        ])

        XCTAssertTrue(status.initialized)
        XCTAssertFalse(status.alreadyInitialized)
        XCTAssertTrue(status.hasLocalNetworkUsageDescription)
        XCTAssertTrue(status.hasBonjourService)
        XCTAssertTrue(status.isReadyForLanDiscovery)
        XCTAssertNil(status.error)
    }

    func testRuntimeReportsMissingBonjourService() {
        let status = MpIOSRuntime.evaluate(infoDictionary: [
            "NSLocalNetworkUsageDescription": "Discover nearby Mp P2P devices.",
            "NSBonjourServices": ["_other._udp"],
        ])

        XCTAssertTrue(status.initialized)
        XCTAssertTrue(status.hasLocalNetworkUsageDescription)
        XCTAssertFalse(status.hasBonjourService)
        XCTAssertFalse(status.isReadyForLanDiscovery)
        XCTAssertEqual(status.error, "Missing NSBonjourServices=_mp-p2p._udp")
    }

    func testRuntimeReportsRepeatedInitializationState() {
        let status = MpIOSRuntime.evaluate(
            infoDictionary: [
                "NSLocalNetworkUsageDescription": "Discover nearby Mp P2P devices.",
                "NSBonjourServices": ["_mp-p2p._udp"],
            ],
            alreadyInitialized: true
        )

        XCTAssertTrue(status.alreadyInitialized)
        XCTAssertTrue(status.isReadyForLanDiscovery)
    }
}
