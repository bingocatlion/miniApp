import XCTest

final class LocalMiniProgramLaunchTests: XCTestCase {
    /// Drives the real launch control and waits for the title rendered by the mini program.
    @MainActor
    func testLaunchSampleFromLocalPackage() {
        let app = XCUIApplication()
        app.launch()
        app.buttons["host-launch-sample"].tap()
        XCTAssertTrue(
            app.staticTexts["示例小程序首页"].waitForExistence(timeout: 15),
            "Dimina should render the compiled mini program's home page"
        )
        let homepage = XCTAttachment(screenshot: app.screenshot())
        homepage.name = "Dimina local sample home"
        homepage.lifetime = .keepAlways
        add(homepage)
    }
}
