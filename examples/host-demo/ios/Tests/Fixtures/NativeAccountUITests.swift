import Vision
import XCTest

final class NativeAccountUITests: XCTestCase {
    /// Drives the real SwiftUI prompts through local Auth and the fixture's delivered OTPs.
    @MainActor
    func testRegistrationPasswordOTPAndCancellation() async throws {
        continueAfterFailure = false
        let endpoint = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_TEST_NATIVE_IOS_ENDPOINT"])
        let base = try XCTUnwrap(URL(string: endpoint))
        let credentials = try JSONDecoder().decode(Credentials.self, from: try await fetch("credentials", from: base))
        let app = XCUIApplication()
        app.launchEnvironment["MP_TEST_NATIVE_IOS_ENDPOINT"] = endpoint
        app.launch()
        expectResult("ready", in: app)
        app.buttons["fixture-invalid"].tap()
        expectResult("platform-1302", in: app)
        XCTAssertFalse(app.textFields["native-account-contact"].exists)

        app.buttons["fixture-bind"].tap()
        XCTAssertTrue(app.textFields["native-account-contact"].waitForExistence(timeout: 6))
        app.buttons["native-account-cancel"].tap()
        expectResult("platform-9003", in: app)

        app.buttons["fixture-bind"].tap()
        XCTAssertTrue(app.buttons["注册"].waitForExistence(timeout: 6))
        app.buttons["注册"].tap()
        enter(credentials.contact, into: app.textFields["native-account-contact"])
        enter(credentials.password, into: app.secureTextFields["native-account-password"])
        app.buttons["native-account-send-code"].tap()
        expectStatus("验证码已发送。", in: app)
        let registerCode = try await fetch("code", from: base)
        enter(String(decoding: registerCode, as: UTF8.self), into: app.textFields["native-account-code"])
        app.buttons["native-account-submit"].tap()
        let reference = try user(in: app)
        try await signOut(in: app)
        expectResult("signed-out", in: app)

        app.buttons["fixture-bind"].tap()
        enter(credentials.contact, into: app.textFields["native-account-contact"])
        enter(credentials.password, into: app.secureTextFields["native-account-password"])
        app.buttons["native-account-submit"].tap()
        XCTAssertEqual(try user(in: app), reference)
        try await signOut(in: app)
        expectResult("signed-out", in: app)

        app.buttons["fixture-require-otp"].tap()
        expectResult("otp-required", in: app)
        app.buttons["fixture-bind"].tap()
        enter(credentials.contact, into: app.textFields["native-account-contact"])
        enter(credentials.password, into: app.secureTextFields["native-account-password"])
        app.buttons["native-account-submit"].tap()
        expectStatus("需要使用验证码登录。", in: app)
        app.buttons["native-account-send-code"].tap()
        expectStatus("请求过于频繁，请稍后重试。", in: app)
        let cooldown = try await fetch("age-registration", from: base)
        XCTAssertEqual(String(decoding: cooldown, as: UTF8.self), "ready")
        app.buttons["native-account-send-code"].tap()
        expectStatus("验证码已发送。", in: app)
        let loginCode = try await fetch("code", from: base)
        enter(String(decoding: loginCode, as: UTF8.self), into: app.textFields["native-account-code"])
        app.buttons["native-account-submit"].tap()
        XCTAssertEqual(try user(in: app), reference)
        try await signOut(in: app)
        expectResult("signed-out", in: app)

        var report = URLRequest(url: base.appendingPathComponent("complete"))
        report.httpMethod = "POST"
        report.httpBody = Data(reference.utf8)
        let (_, response) = try await URLSession.shared.data(for: report)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
    }

    private struct Credentials: Decodable { let contact: String; let password: String }

    /// Waits for both the sheet and its keyboard to release the host controls.
    @MainActor private func signOut(in app: XCUIApplication) async throws {
        let button = app.buttons["fixture-logout"]
        let contact = app.textFields["native-account-contact"]
        for _ in 0..<40 {
            if !contact.exists, button.isEnabled {
                if button.isHittable {
                    button.tap()
                    return
                }
                dismissPasswordSheet(in: app)
            }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        let screenshot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        screenshot.name = "Host focus after authentication"
        add(screenshot)
        XCTFail("host focus after authentication, sheet=\(contact.exists), enabled=\(button.isEnabled), hittable=\(button.isHittable)")
        throw CocoaError(.userCancelled)
    }

    /// The Passwords service uses a remote window outside the app's accessibility tree.
    @MainActor private func dismissPasswordSheet(in app: XCUIApplication) {
        guard let screenshot = XCUIScreen.main.screenshot().image.cgImage else { return }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .fast
        request.recognitionLanguages = ["en-US"]
        request.usesLanguageCorrection = false
        request.usesCPUOnly = true
        guard (try? VNImageRequestHandler(cgImage: screenshot).perform([request])) != nil,
              let text = request.results, text.contains(where: {
                  $0.topCandidates(1).first?.string == "Save Password?"
              }), let decline = text.first(where: {
                  $0.topCandidates(1).first?.string == "Not Now"
              }) else { return }
        let button = decline.boundingBox
        app.coordinate(withNormalizedOffset: CGVector(dx: button.midX, dy: 1 - button.midY)).tap()
    }

    /// Receives values directly from the test fixture's loopback listener.
    private func fetch(_ path: String, from base: URL) async throws -> Data {
        let (data, response) = try await URLSession.shared.data(from: base.appendingPathComponent(path))
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
        return data
    }

    /// Fills an accessible field after the sheet appears.
    @MainActor private func enter(_ value: String, into field: XCUIElement) {
        XCTAssertTrue(field.waitForExistence(timeout: 6))
        field.tap()
        field.typeText(value)
    }

    /// Matches stable, redacted fixture results.
    @MainActor private func expectResult(_ value: String, in app: XCUIApplication) {
        XCTAssertTrue(text("fixture-result", with: "label == %@", value: value, in: app).waitForExistence(timeout: 8))
    }

    /// Waits for a visible authentication status, preserving asynchronous transitions.
    @MainActor private func expectStatus(_ value: String, in app: XCUIApplication) {
        XCTAssertTrue(text("native-account-status", with: "label == %@", value: value, in: app).waitForExistence(timeout: 8))
    }

    /// Reads only the bound public user reference reported by the simulator fixture.
    @MainActor private func user(in app: XCUIApplication) throws -> String {
        let reference = text("fixture-result", with: "label BEGINSWITH %@", value: "mp_usr_", in: app)
        XCTAssertTrue(reference.waitForExistence(timeout: 8))
        return reference.label
    }

    /// Narrows a text query to the result or status accessibility identifier.
    @MainActor private func text(_ identifier: String, with format: String, value: String, in app: XCUIApplication) -> XCUIElement {
        app.staticTexts.matching(identifier: identifier).matching(NSPredicate(format: format, value)).firstMatch
    }
}
