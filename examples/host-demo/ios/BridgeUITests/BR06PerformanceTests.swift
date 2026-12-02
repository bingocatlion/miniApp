import Foundation
import XCTest

final class BR06PerformanceTests: XCTestCase {
    /// Measures the actual worker entry and main-thread callback against the BR-06 budget.
    @MainActor
    func testPublishedBridgeHelloPerformance() throws {
        let environment = ProcessInfo.processInfo.environment
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] = try XCTUnwrap(
            environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"]
        )
        app.launchEnvironment["MP_HOST_BRIDGE_PERF"] = try XCTUnwrap(environment["MP_HOST_BRIDGE_PERF"])
        app.launch()
        let launch = app.buttons["host-launch-sample"]
        XCTAssertTrue(launch.waitForExistence(timeout: 5))
        launch.tap()
        XCTAssertTrue(app.staticTexts["BR-06 小程序回调通过"].waitForExistence(timeout: 45))

        let close = app.buttons["Close"]
        XCTAssertTrue(close.waitForExistence(timeout: 5))
        close.tap()
        let report = app.staticTexts["host-bridge-performance-result"]
        XCTAssertTrue(report.waitForExistence(timeout: 5), "missing native BR-06 handler report")
        guard report.exists else { return }
        let fields = Dictionary(uniqueKeysWithValues: report.label.split(separator: " ").compactMap { token in
            let pair = token.split(separator: "=", maxSplits: 1)
            guard pair.count == 2, let value = Int(pair[1]) else { return nil as (String, Int)? }
            return (String(pair[0]), value)
        })
        XCTAssertEqual(fields["handler_samples"], 1000)
        XCTAssertEqual(fields["reply_samples"], 1000)
        XCTAssertEqual(fields["handler_main"], 0)
        XCTAssertEqual(fields["reply_main"], 1000)
        XCTAssertLessThan(try XCTUnwrap(fields["handler_p99_ns"]), 1_000_000)
        XCTAssertLessThan(try XCTUnwrap(fields["reply_p99_ns"]), 1_000_000)
        print("BR06_IOS \(report.label)")
    }
}
