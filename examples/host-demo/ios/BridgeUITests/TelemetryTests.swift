import Foundation
import XCTest

final class TelemetryTests: XCTestCase {
    /// Reads the actual bridge replies from the downloaded package's Dimina page.
    @MainActor
    func testPublishedReleaseReportsOneLaunchEvent() throws {
        continueAfterFailure = false
        let environment = ProcessInfo.processInfo.environment
        let endpoint = try XCTUnwrap(environment["MP_HOST_PUBLISHED_FIXTURE"])
        let version = try XCTUnwrap(environment["MP_HOST_EXPECTED_RELEASE_VERSION"])
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_PUBLISHED_FIXTURE"] = endpoint
        app.launch()

        let publish = app.buttons["host-launch-sample"]
        XCTAssertTrue(publish.waitForExistence(timeout: 10))
        publish.tap()
        XCTAssertTrue(app.staticTexts["已收到宿主启动参数"].waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["iOS 宿主桥已连接"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["已读取发布版本 \(version)"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["已上报一条启动事件"].waitForExistence(timeout: 20))
    }
}
