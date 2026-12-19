import Foundation
import XCTest

final class BridgeCatalogTests: XCTestCase {
    /// Runs the shared one-shot matrix and watches through the actual iOS worker.
    @MainActor
    func testCompleteSharedCatalog() throws {
        let app = try runCatalog("full")
        try acknowledge("MP_CATALOG_READY:75:6", in: app)
        try acknowledge("MP_CATALOG_IM_DENIED", in: app)
        try acknowledge("MP_CATALOG_END:6", in: app)
        XCTAssertTrue(app.staticTexts["MP_CATALOG_NATIVE_OK"].waitForExistence(timeout: 10))
    }

    /// Verifies the compiled-out error on a real SDK built without P2P.
    @MainActor
    func testReducedCatalogSurface() throws {
        let app = try runCatalog("reduced")
        XCTAssertTrue(app.staticTexts["MP_CATALOG_REDUCED:9012"].waitForExistence(timeout: 15))
    }

    /// Starts one fresh fixture using loopback addresses and test assets supplied by the runner.
    @MainActor
    private func runCatalog(_ variant: String) throws -> XCUIApplication {
        continueAfterFailure = false
        let environment = ProcessInfo.processInfo.environment
        let app = XCUIApplication()
        for key in ["MP_HOST_BRIDGE_FIXTURE_ORIGIN", "MP_HOST_BRIDGE_CATALOG_PATH"] {
            app.launchEnvironment[key] = try XCTUnwrap(environment[key])
        }
        if variant == "full" {
            for key in ["MP_HOST_BRIDGE_CATALOG_TLS", "SSL_CERT_FILE"] {
                app.launchEnvironment[key] = try XCTUnwrap(environment[key])
            }
        }
        app.launchEnvironment["MP_HOST_BRIDGE_CATALOG"] = variant
        app.launch()
        let launch = app.buttons["host-launch-sample"]
        XCTAssertTrue(launch.waitForExistence(timeout: 5))
        launch.tap()
        return app
    }

    /// Stops immediately on the worker's first failed assertion.
    @MainActor
    private func acknowledge(_ expected: String, in app: XCUIApplication) throws {
        let receipt = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "MP_CATALOG_")).firstMatch
        XCTAssertTrue(receipt.waitForExistence(timeout: 45), "missing \(expected)")
        XCTAssertEqual(receipt.label, expected)
        let next = app.buttons["继续"]
        XCTAssertTrue(next.waitForExistence(timeout: 5))
        next.tap()
        let gone = NSPredicate(format: "exists == false")
        _ = XCTWaiter.wait(for: [XCTNSPredicateExpectation(predicate: gone, object: app.staticTexts[expected])], timeout: 5)
    }
}
