import Foundation
import XCTest

final class HostSdkPerformanceUITests: XCTestCase {
    /// Measures a new demo process through the real configuration import entry point.
    @MainActor
    func testColdStartAndMainThreadStoreCalls() async throws {
        let endpoint = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_SDK_PERF_FIXTURE"])
        let base = try XCTUnwrap(URL(string: endpoint))
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_SDK_PERF_FIXTURE"] = endpoint
        app.launch()
        app.tabBars.buttons["IM"].tap()
        let start = app.buttons["host-im-import"]
        XCTAssertTrue(start.waitForExistence(timeout: 8))

        var request = URLRequest(url: base.appendingPathComponent("armed"))
        request.httpMethod = "POST"
        request.httpBody = Data("{}".utf8)
        let (_, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
        start.tap()
        let result = app.staticTexts["host-im-result"]
        XCTAssertTrue(result.waitForExistence(timeout: 20))
        XCTAssertEqual(result.label, "SDK 性能已测量")
    }
}
