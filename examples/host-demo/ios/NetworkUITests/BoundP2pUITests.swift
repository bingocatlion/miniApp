import UIKit
import XCTest

final class BoundP2pUITests: XCTestCase {
    /// Drives two independent app containers through the real Auth, Wire2 and Iroh contract.
    @MainActor
    func testBidirectionalP2pAndOfflineMailbox() async throws {
        let fixture = try XCTUnwrap(ProcessInfo.processInfo.environment["MP_HOST_P2P_UI_FIXTURE"])
        let endpoint = try XCTUnwrap(URL(string: fixture))
        XCTAssertEqual(endpoint.host, "127.0.0.1")
        let apps = ["sender": XCUIApplication(bundleIdentifier: "co.mp.demo.host-im.p2psender"),
                    "receiver": XCUIApplication()]
        var bound: Set<String> = []
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        try await post("armed", to: endpoint)
        while true {
            let command = try decoder.decode(Command.self, from: try await request("next", from: endpoint))
            if command.action == "finish" {
                XCTAssertTrue(bound.isEmpty)
                return
            }
            let role = try XCTUnwrap(command.role)
            let app = try XCTUnwrap(apps[role])
            let configuration = endpoint.appendingPathComponent(role)
            if command.action == "bind" {
                XCTAssertTrue(bound.insert(role).inserted)
                app.launchEnvironment["MP_HOST_P2P_UI_FIXTURE"] = configuration.absoluteString
                app.launch()
                let listener = try bindAndListen(app)
                let encoded = String(decoding: try JSONEncoder().encode(listener), as: UTF8.self)
                try await report("LISTENER", encoded, to: configuration)
            } else {
                XCTAssertTrue(bound.contains(role))
                app.activate()
                let (name, value) = try perform(command, in: app)
                if name == "FINISHED" {
                    bound.remove(role)
                    app.terminate()
                }
                try await report(name, value, to: configuration)
            }
        }
    }

    private struct Command: Decodable {
        let role: String?
        let action: String
        let peer: Peer?
        let payloadByte: UInt8?
        let traceId: String?
        let found: Bool?
    }

    private struct Peer: Decodable {
        let endpointId: String

        var buttonID: String { "host-p2p-peer-\(endpointId)" }
    }

    /// Opens the P2P tab and returns the endpoint shown by the successful listener registration.
    @MainActor
    private func bindAndListen(_ app: XCUIApplication) throws -> String {
        let tab = app.tabBars.buttons["P2P"]
        try tap(tab, in: app)
        try tap(app.buttons["host-p2p-import"], in: app)
        try tap(app.buttons["监听或续期"], in: app)
        let listener = app.staticTexts["host-p2p-listener"]
        XCTAssertTrue(listener.waitForExistence(timeout: 8))
        return try XCTUnwrap(listener.exists ? endpointID(listener) : nil, "the screen displays the registered Iroh endpoint")
    }

    /// Operates native P2P controls and reports the result shown on the current screen.
    @MainActor
    private func perform(_ command: Command, in app: XCUIApplication) throws -> (String, String) {
        switch command.action {
        case "peer_event":
            try tap(app.buttons["发现在线设备"], in: app, down: false)
            let discovered = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "发现 ")).firstMatch
            XCTAssertTrue(discovered.waitForExistence(timeout: 5))
            let visible = app.buttons[try XCTUnwrap(command.peer).buttonID].exists
            XCTAssertEqual(visible, try XCTUnwrap(command.found))
            return ("PEER_EVENT", String(visible))
        case "send":
            let peer = try XCTUnwrap(command.peer)
            try tap(app.buttons[peer.buttonID], in: app, down: false)
            XCTAssertTrue(app.staticTexts["已建立直连"].waitForExistence(timeout: 7))
            return ("SENT", try send(try XCTUnwrap(command.payloadByte), expected: "已直连送达", in: app))
        case "send_offline":
            return ("QUEUED", try send(0x71, expected: "已存入对方邮箱", in: app))
        case "receive":
            let trace = try XCTUnwrap(command.traceId)
            try tap(app.buttons["接收直连数据"], in: app)
            try checkPayload(kind: "direct", trace: trace, byte: try XCTUnwrap(command.payloadByte),
                             endpoint: try XCTUnwrap(command.peer).endpointId, in: app)
            return ("RECEIVED", trace)
        case "sync_mailbox":
            let trace = try XCTUnwrap(command.traceId)
            for _ in 0..<2 {
                try tap(app.buttons["同步邮箱"], in: app)
                try checkPayload(kind: "mailbox", trace: trace, byte: 0x71, endpoint: nil, in: app)
            }
            try tap(app.buttons["确认处理这 1 条消息"], in: app, down: false)
            checkNotice("已确认 1 条，邮箱已无 0 条", in: app)
            try checkEmptyMailbox(in: app)
            return ("MAILBOX_SYNC", trace)
        case "check_mailbox_empty":
            try checkEmptyMailbox(in: app)
            return ("MAILBOX_EMPTY", "")
        case "unbind":
            try tap(app.buttons["关闭宿主会话"], in: app, down: false)
            XCTAssertTrue(app.buttons["host-p2p-import"].waitForExistence(timeout: 8))
            return ("FINISHED", "")
        default:
            throw TestFailure.unknownCommand
        }
    }

    /// Uses the normal editor's paste menu to send the complete 1 KiB encrypted fixture.
    @MainActor
    private func send(_ byte: UInt8, expected: String, in app: XCUIApplication) throws -> String {
        let draft = app.descendants(matching: .any)["host-p2p-draft"].firstMatch
        try tap(draft, in: app)
        UIPasteboard.general.string = payload(byte)
        draft.press(forDuration: 1)
        let menuItem = app.menuItems["Paste"]
        let paste = menuItem.waitForExistence(timeout: 2) ? menuItem : app.buttons["Paste"]
        try tap(paste, in: app)
        XCTAssertEqual(draft.value as? String, payload(byte))
        try tap(app.buttons["host-p2p-finish-editing"], in: app)
        let previous = app.staticTexts["host-p2p-send-trace"].firstMatch
        let previousTrace = previous.exists ? previous.label : ""
        try tap(app.buttons["发送密文"], in: app)
        let receipt = app.staticTexts.matching(identifier: "host-p2p-send-trace").matching(
            NSPredicate(format: "label != %@", previousTrace)
        ).firstMatch
        XCTAssertTrue(receipt.waitForExistence(timeout: 8))
        let delivery = app.staticTexts["host-p2p-delivery"]
        XCTAssertTrue([delivery.label, delivery.value as? String ?? ""].contains(expected))
        return receipt.label
    }

    /// Reads the displayed trace and expanded Base64, plus the authenticated direct sender if present.
    @MainActor
    private func checkPayload(kind: String, trace: String, byte: UInt8, endpoint: String?, in app: XCUIApplication) throws {
        let identifier = "host-p2p-\(kind)-\(trace)"
        let row = app.buttons[identifier]
        try tap(row, in: app)
        let details = app.staticTexts.matching(identifier: identifier)
        if let endpoint {
            XCTAssertTrue(details.matching(NSPredicate(format: "label == %@", endpoint)).firstMatch.exists)
        }
        let bytes = details.matching(NSPredicate(format: "label == %@", payload(byte))).firstMatch
        // The long selectable text can start below the viewport after opening the disclosure row.
        for _ in 0..<4 where !bytes.exists { app.swipeUp() }
        XCTAssertTrue(bytes.exists)
        try tap(row, in: app, down: false)
    }

    /// Checks that a fresh visible sync result contains no unconfirmed records.
    @MainActor
    private func checkEmptyMailbox(in app: XCUIApplication) throws {
        try tap(app.buttons["同步邮箱"], in: app)
        checkNotice("邮箱返回 0 条消息", in: app)
        XCTAssertFalse(app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@", "确认处理这 ")).firstMatch.exists)
    }

    /// Reads the operation notice at the top of the form after a mailbox action below it.
    @MainActor
    private func checkNotice(_ notice: String, in app: XCUIApplication) {
        let status = app.staticTexts[notice]
        for _ in 0..<5 where !status.exists { app.swipeDown() }
        XCTAssertTrue(status.waitForExistence(timeout: 4))
    }

    /// Scrolls the real form when a control is outside the visible bounds.
    @MainActor
    private func tap(_ element: XCUIElement, in app: XCUIApplication, down: Bool = true) throws {
        for _ in 0..<5 {
            if element.exists, element.isHittable {
                element.tap()
                return
            }
            if down { app.swipeUp() } else { app.swipeDown() }
        }
        throw TestFailure.invisibleControl
    }

    /// Reads the actual Iroh endpoint text even when SwiftUI exposes it as an accessibility value.
    @MainActor
    private func endpointID(_ element: XCUIElement) -> String? {
        for text in [element.label, element.value as? String ?? ""] {
            if let identifier = text.range(of: "[0-9a-f]{64}", options: .regularExpression) {
                return String(text[identifier])
            }
        }
        return nil
    }

    /// Builds a deterministic encrypted fixture without logging its contents.
    private func payload(_ byte: UInt8) -> String {
        Data(repeating: byte, count: 1024).base64EncodedString()
    }

    /// Exchanges commands and observations only with the localhost test harness.
    @discardableResult
    private func request(_ path: String, from base: URL, body: [String: String]? = nil) async throws -> Data {
        var request = URLRequest(url: base.appendingPathComponent(path))
        if let body {
            request.httpMethod = "POST"
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        let (bytes, response) = try await URLSession.shared.data(for: request)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else { throw TestFailure.invalidFixtureResponse }
        return bytes
    }

    /// Posts a small UI-derived receipt to the isolated account's contract stream.
    private func report(_ name: String, _ value: String, to base: URL) async throws {
        try await post("event", to: base, body: ["name": name, "value": value])
    }

    /// Uses POST for operator observations so they cannot be served from a cache.
    private func post(_ path: String, to base: URL, body: [String: String] = [:]) async throws {
        try await request(path, from: base, body: body)
    }

    private enum TestFailure: Error {
        case invalidFixtureResponse, invisibleControl, unknownCommand
    }
}
