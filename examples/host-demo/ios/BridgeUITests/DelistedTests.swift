import Foundation
import XCTest

final class DelistedTests: XCTestCase {
    /// Keeps the rejection from the actual server when its transport later disconnects.
    @MainActor
    func testDelistedReleaseStaysRefusedOffline() async throws {
        continueAfterFailure = false
        let endpoint = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_PUBLISHED_FIXTURE"])
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_PUBLISHED_FIXTURE"] = endpoint
        app.launch()

        let publish = app.buttons["host-launch-sample"]
        let ticket = app.staticTexts["已收到宿主启动参数"]
        XCTAssertTrue(publish.waitForExistence(timeout: 10))
        publish.tap()
        XCTAssertTrue(ticket.waitForExistence(timeout: 30))

        let close = app.buttons["Close"]
        XCTAssertTrue(close.waitForExistence(timeout: 10))
        close.tap()
        XCTAssertTrue(app.staticTexts["已撤销票据并保留安装包"].waitForExistence(timeout: 10))

        let refused = app.staticTexts["9018 delisted keep 已保留安装包"]
        for transition in ["delist", "offline"] {
            try await setDistribution(transition, endpoint: endpoint)
            publish.tap()
            XCTAssertTrue(refused.waitForExistence(timeout: 15), transition)
            XCTAssertTrue(publish.isEnabled, transition)
            XCTAssertFalse(ticket.exists, transition)
            XCTAssertFalse(close.exists, transition)
        }
    }

    /// Changes only the disposable fixture's listing or test relay connectivity.
    private func setDistribution(_ transition: String, endpoint: String) async throws {
        let url = try XCTUnwrap(URL(string: endpoint + "/" + transition))
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 20)
        request.httpMethod = "POST"
        let (_, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
    }
}
