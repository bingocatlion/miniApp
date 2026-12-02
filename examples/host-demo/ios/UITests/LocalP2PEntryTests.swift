#if MP_HOST_P2P
import XCTest

final class LocalP2PEntryTests: XCTestCase {
    /// Opens the optional P2P interface and confirms it presents the system JSON importer.
    @MainActor
    func testP2PTabOpensConfigurationImporter() {
        let app = XCUIApplication()
        app.launch()
        let tab = app.tabBars.buttons["P2P"]
        XCTAssertTrue(tab.waitForExistence(timeout: 5))
        tab.tap()
        XCTAssertTrue(app.navigationBars["宿主 P2P 演示"].exists)
        let importButton = app.buttons["导入本机配置"]
        XCTAssertTrue(importButton.waitForExistence(timeout: 5))
        importButton.tap()
        // The system DocumentManager service cold-launches in its own process.
        let cancel = app.buttons.matching(NSPredicate(format: "label IN %@", ["Cancel", "Close"])).firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 15))
        guard cancel.exists else { return }
        let picker = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        picker.name = "System configuration importer"
        picker.lifetime = .keepAlways
        add(picker)
        cancel.tap()
        XCTAssertTrue(importButton.waitForExistence(timeout: 5))

        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = "P2P host configuration"
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
#endif
