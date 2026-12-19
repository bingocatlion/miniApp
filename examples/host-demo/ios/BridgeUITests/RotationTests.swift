import Foundation
import XCTest

final class RotationTests: XCTestCase {
    /// Makes Dimina use the pre- and post-rotation URLs from the same native SDK instance.
    @MainActor
    func testPublishedLaunchAcrossManifestRotation() async throws {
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
        XCTAssertFalse(ticket.exists)

        publish.tap()
        XCTAssertTrue(ticket.waitForExistence(timeout: 30))
        try await waitForManifestReads(endpoint: endpoint)
    }

    /// Keeps the second container alive until the asynchronous update check reaches the relay.
    private func waitForManifestReads(endpoint: String) async throws {
        let url = try XCTUnwrap(URL(string: endpoint + "/observed"))
        let deadline = ContinuousClock.now + .seconds(15)
        while ContinuousClock.now < deadline {
            let request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 5)
            let (_, response) = try await URLSession.shared.data(for: request)
            if (response as? HTTPURLResponse)?.statusCode == 200 { return }
            try await Task.sleep(for: .milliseconds(200))
        }
        XCTFail("Dimina did not send both manifest requests")
    }
}
