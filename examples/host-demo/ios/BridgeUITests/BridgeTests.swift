import Foundation
import XCTest

final class BridgeTests: XCTestCase {
    /// Runs extBridge calls from an actual Dimina mini program and asserts native replies.
    @MainActor
    func testOneShotBridgeFromDiminaContainer() throws {
        let origin = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"])
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] = origin
        app.launch()
        app.buttons["host-launch-sample"].tap()
        XCTAssertTrue(app.staticTexts["iOS 宿主桥已连接"].waitForExistence(timeout: 15), app.debugDescription)
        XCTAssertTrue(app.staticTexts["跨应用票据已拒绝"].exists)
        XCTAssertTrue(app.staticTexts["参数格式错误已回传"].exists)
    }
}
