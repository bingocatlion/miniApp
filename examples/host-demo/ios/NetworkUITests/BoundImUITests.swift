import Foundation
import XCTest

final class BoundImUITests: XCTestCase {
    /// Exercises one visible host against an independent native SDK account on the real gateway.
    @MainActor
    func testPrivateChatWithBoundPeer() async throws {
        let endpoint = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_IM_UI_FIXTURE"])
        let base = try XCTUnwrap(URL(string: endpoint))
        let app = XCUIApplication()
        app.launchEnvironment["MP_HOST_IM_UI_FIXTURE"] = endpoint
        app.launch()
        app.tabBars.buttons["IM"].tap()
        XCTAssertTrue(app.buttons["host-im-import"].waitForExistence(timeout: 5))
        try await post("armed", to: base)
        let peerID = try await get("peer", from: base)
        app.buttons["host-im-import"].tap()
        let connected = app.staticTexts.matching(identifier: "host-im-test-connection").matching(
            NSPredicate(format: "label == %@", "在线")
        ).firstMatch
        XCTAssertTrue(connected.waitForExistence(timeout: 10), app.debugDescription)

        let peer = app.textFields["host-im-peer"]
        peer.tap()
        peer.typeText(String(decoding: peerID, as: UTF8.self))
        app.buttons["打开会话并读取历史"].tap()
        XCTAssertTrue(app.textFields["host-im-draft"].waitForExistence(timeout: 5))
        try await post("ready", to: base)

        // The message row can be below the fold on narrow simulators.
        app.swipeUp()
        let received = app.staticTexts["left-online"]
        XCTAssertTrue(received.waitForExistence(timeout: 8), "the online peer message must be visible")
        let sequence = try XCTUnwrap(Int64(received.identifier.replacingOccurrences(of: "host-im-message-", with: "")))
        try await post("received", to: base, json: ["seq": sequence, "text": received.label])

        var lastSequence: Int64 = 0
        while true {
            let command = try JSONDecoder().decode(Command.self, from: try await get("next", from: base))
            if command.action == "unbind" {
                let close = app.buttons["关闭宿主会话"]
                for _ in 0..<3 where !close.isHittable { app.swipeDown() }
                XCTAssertTrue(close.isHittable)
                close.tap()
                XCTAssertTrue(app.buttons["host-im-import"].waitForExistence(timeout: 5))
                try await post("finished", to: base)
                return
            }
            if command.action == "background-for-push" {
                try await backgroundForPush(app, endpoint: base)
                continue
            }
            if command.action == "open-push" {
                try await openPush(app, endpoint: base)
                continue
            }
            XCTAssertEqual(command.action, "send")
            let draft = app.textFields["host-im-draft"]
            draft.tap()
            draft.typeText(try XCTUnwrap(command.text))
            app.buttons["发送"].tap()
            let receipt = app.staticTexts.matching(identifier: "host-im-test-sent").matching(
                NSPredicate(format: "label != %@", String(lastSequence))
            ).firstMatch
            XCTAssertTrue(receipt.waitForExistence(timeout: 8))
            lastSequence = try XCTUnwrap(Int64(receipt.label))
            try await post("sent", to: base, json: ["seq": lastSequence])
        }
    }

    /// Opts in through the demo and moves the connected recipient to SpringBoard.
    @MainActor
    private func backgroundForPush(_ app: XCUIApplication, endpoint: URL) async throws {
        if !app.buttons["host-im-enable-notifications"].isHittable { app.swipeDown() }
        let enable = app.buttons["host-im-enable-notifications"]
        try XCTUnwrap(enable.waitForExistence(timeout: 5) ? enable : nil,
                      "the demo did not expose notification opt-in").tap()
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let allow = springboard.buttons["Allow"]
        if allow.waitForExistence(timeout: 4) { allow.tap() }
        XCTAssertTrue(app.staticTexts["系统通知已启用"].waitForExistence(timeout: 6))
        app.tabBars.buttons["本地小程序"].tap()
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 5))
        try await post("push-backgrounded", to: endpoint)
    }

    /// Taps the simulator's notification and verifies the newly committed messages on screen.
    @MainActor
    private func openPush(_ app: XCUIApplication, endpoint: URL) async throws {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let alert = springboard.staticTexts["New message"].firstMatch
        if !alert.waitForExistence(timeout: 4) {
            springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.01)).press(
                forDuration: 0.05,
                thenDragTo: springboard.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.7))
            )
        }
        XCTAssertTrue(alert.waitForExistence(timeout: 8), springboard.debugDescription)
        alert.tap()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 8))
        XCTAssertTrue(app.staticTexts["已打开通知中的私聊"].waitForExistence(timeout: 12))
        app.swipeUp()
        var positions: [Int64] = []
        for index in 1...5 {
            let row = app.staticTexts["ios-offline-\(index)"]
            if !row.exists { app.swipeUp() }
            XCTAssertTrue(row.waitForExistence(timeout: 5))
            positions.append(try XCTUnwrap(Int64(row.identifier.replacingOccurrences(of: "host-im-message-", with: ""))))
        }
        try await post("push-opened", to: endpoint, json: ["positions": positions])
    }

    private struct Command: Decodable {
        let action: String
        let text: String?
    }

    /// Reads a command, account ID or fixture value from the local in-memory harness.
    private func get(_ path: String, from base: URL) async throws -> Data {
        let (data, response) = try await URLSession.shared.data(from: base.appendingPathComponent(path))
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
        return data
    }

    /// Reports only UI observations and native message sequence receipts.
    private func post(_ path: String, to base: URL, json: [String: Any] = [:]) async throws {
        var request = URLRequest(url: base.appendingPathComponent(path))
        request.httpMethod = "POST"
        request.httpBody = try JSONSerialization.data(withJSONObject: json)
        let (_, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200)
    }
}
