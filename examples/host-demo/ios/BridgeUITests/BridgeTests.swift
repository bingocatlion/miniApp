import Foundation
import XCTest

final class BridgeTests: XCTestCase {
    /// Exercises the callback from two fresh launches and checks that an old route cannot receive.
    @MainActor
    func testDiminaStreamsOnlyToTheCurrentLaunchRoute() throws {
        let origin = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"])
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] = origin
        app.launchEnvironment["MP_HOST_BRIDGE_STREAM"] = "1"
        app.launch()
        let launch = app.buttons["host-launch-sample"]
        XCTAssertTrue(launch.waitForExistence(timeout: 5))

        launch.tap()
        let result = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "iOS ")).firstMatch
        XCTAssertTrue(result.waitForExistence(timeout: 15))
        XCTAssertEqual(result.label, "iOS 启动订阅通过")
        let close = app.buttons["Close"]
        XCTAssertTrue(close.waitForExistence(timeout: 5))
        close.tap()
        XCTAssertTrue(app.staticTexts["已撤销票据并保留安装包"].waitForExistence(timeout: 5))

        launch.tap()
        XCTAssertTrue(result.waitForExistence(timeout: 15))
        XCTAssertEqual(result.label, "iOS 重启订阅和旧路由隔离通过")
    }

    /// Runs BR-08 and BD-02 with a real Swift SDK and a cold Dimina install.
    @MainActor
    func testPublishedLaunchAndRefusalFromDiminaContainer() async throws {
        let origin = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"])
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] = origin
        app.launch()
        let launch = app.buttons["host-launch-sample"]
        XCTAssertTrue(launch.waitForExistence(timeout: 5))
        launch.tap()

        let receivedTicket = app.staticTexts["已收到宿主启动参数"]
        XCTAssertTrue(receivedTicket.waitForExistence(timeout: 15))
        XCTAssertTrue(app.staticTexts["iOS 宿主桥已连接"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["跨应用票据已拒绝"].exists)
        XCTAssertTrue(app.staticTexts["参数格式错误已回传"].exists)

        let close = app.buttons["Close"]
        XCTAssertTrue(close.waitForExistence(timeout: 5))
        close.tap()
        XCTAssertTrue(app.staticTexts["已撤销票据并保留安装包"].waitForExistence(timeout: 5))

        try await setDistributionMode("refused", origin: origin)
        launch.tap()
        XCTAssertTrue(app.staticTexts["9018 delisted keep 已保留安装包"].waitForExistence(timeout: 5))
        XCTAssertFalse(receivedTicket.exists)

        try await setDistributionMode("uninstall", origin: origin)
        launch.tap()
        XCTAssertTrue(app.staticTexts["9018 delisted uninstall 已卸载安装包"].waitForExistence(timeout: 5))
        XCTAssertFalse(receivedTicket.exists)
    }

    /// Updates the local fixture without passing any SDK credential through XCTest.
    private func setDistributionMode(_ mode: String, origin: String) async throws {
        let url = try XCTUnwrap(URL(string: origin + "/__demo/state"))
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(["mode": mode])
        let (_, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
    }
}
