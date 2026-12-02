import CryptoKit
import Foundation
import OSLog
import SwiftUI
import UniformTypeIdentifiers
#if canImport(MpSdk)
import MpSdk
#endif

@main
struct HostImDemoApp: App {
    /// Creates one demo model for this app window.
    var body: some Scene {
        WindowGroup {
            TabView {
                DiminaLaunchScreen()
                    .tabItem { Label("本地小程序", systemImage: "square.grid.2x2") }
                HostImScreen()
                    .tabItem { Label("IM", systemImage: "bubble.left.and.bubble.right") }
            }
        }
    }
}

private struct HostImScreen: View {
    @StateObject private var model = HostImModel()
    @State private var importConfiguration = false
    @State private var peer = ""
    @State private var draft = ""

    /// Shows account binding, connection controls, and a small committed-message timeline.
    var body: some View {
        NavigationStack {
            Form {
                Section("宿主会话") {
                    if let account = model.accountID {
                        LabeledContent("本机 IM 账号", value: account)
                        LabeledContent("连接状态", value: model.connection)
                        #if MP_HOST_IM_UI_TEST
                        Text(model.connection).accessibilityIdentifier("host-im-test-connection")
                        #endif
                        Button("重新连接") { Task { await model.reconnect() } }
                        Button("断开连接") { Task { await model.disconnect() } }
                        Button("关闭宿主会话", role: .destructive) { Task { await model.close() } }
                    } else {
                        Button("导入本机配置") {
                            #if MP_HOST_IM_UI_TEST
                            if let endpoint = ProcessInfo.processInfo.environment["MP_HOST_IM_UI_FIXTURE"] {
                                Task { await model.start { try await HostImFixtureConfig.fetch(endpoint) } }
                                return
                            }
                            #endif
                            importConfiguration = true
                        }
                        .accessibilityIdentifier("host-im-import")
                    }
                    if let notice = model.notice {
                        Text(notice).accessibilityIdentifier("host-im-result")
                    }
                }
                .disabled(model.busy)

                if model.accountID != nil {
                    Section("私聊") {
                        TextField("对方 IM 账号", text: $peer)
                            .keyboardType(.numberPad)
                            .accessibilityIdentifier("host-im-peer")
                        Button("打开会话并读取历史") { Task { await model.open(peer: peer) } }
                        if let conversation = model.conversation, model.matches(peer: peer) {
                            Text(conversation.reference).font(.caption)
                            TextField("输入消息", text: $draft)
                                .accessibilityIdentifier("host-im-draft")
                            #if MP_HOST_IM_UI_TEST
                            if let sequence = model.testSequence {
                                Text(String(sequence)).accessibilityIdentifier("host-im-test-sent")
                            }
                            #endif
                            Button("发送") {
                                Task {
                                    if await model.send(draft) { draft = "" }
                                }
                            }
                            .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    }
                    .disabled(model.busy)

                    if model.conversation != nil {
                        Section("消息") {
                            ForEach(model.messages) { message in
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(message.outgoing ? "我" : "对方").font(.caption)
                                    Text(message.text)
                                        .accessibilityIdentifier("host-im-message-\(message.id)")
                                }
                            }
                        }
                    }
                }
            }
            .navigationTitle("宿主 IM 演示")
            .onChange(of: model.accountID) { _ in
                peer = ""
                draft = ""
            }
            .fileImporter(isPresented: $importConfiguration, allowedContentTypes: [.json]) { result in
                Task {
                    switch result {
                    case .success(let url):
                        await model.start { try HostImConfiguration.open(url) }
                    case .failure: model.notice = "无法读取本机配置"
                    }
                }
            }
        }
    }
}

/// Credentials supplied via the system file picker. The app keeps no copy of the imported file.
private struct HostImConfiguration: Decodable {
    let appId: String
    let wireAppRef: String
    let origin: String
    let hostKey: String
    let hostSecret: String
    let hostUserToken: String
    let signerSeed: [UInt8]
    let noiseKey: [UInt8]
    let deviceId: String
    let imUserId: String

    /// Reads a security-scoped URL and enforces the device and local-account input contract.
    static func open(_ url: URL) throws -> HostImConfiguration {
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        return try parse(Data(contentsOf: url))
    }

    /// Applies the same validation to configuration obtained through either host input.
    static func parse(_ data: Data) throws -> HostImConfiguration {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let config = try decoder.decode(Self.self, from: data)
        guard config.signerSeed.count == 32, config.noiseKey.count == 32,
              let id = Int64(config.imUserId), id > 0, String(id) == config.imUserId else {
            throw AppError.invalidConfiguration
        }
        return config
    }
}

#if MP_HOST_IM_UI_TEST
/// Admits only an ephemeral loopback fixture. JSON credentials stay in memory.
private enum HostImFixtureConfig {
    /// Stages the fixture's public trust certificate and parses the same host configuration as Files.
    static func fetch(_ endpoint: String) async throws -> HostImConfiguration {
        guard let base = URL(string: endpoint), base.scheme == "http", base.host == "127.0.0.1" else {
            throw AppError.invalidConfiguration
        }
        let source = URLSession(configuration: .ephemeral)
        defer { source.finishTasksAndInvalidate() }
        let (cert, _) = try await source.data(from: base.appendingPathComponent("certificate"))
        let certURL = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("host-im-fixture-public.pem")
        try cert.write(to: certURL, options: .atomic)
        setenv("SSL_CERT_FILE", certURL.path, 1)
        let (data, _) = try await source.data(from: base.appendingPathComponent("configuration"))
        return try HostImConfiguration.parse(data)
    }
}
#endif

private enum AppError: Error {
    case invalidConfiguration
    case launchDenied
}

/// Signs only challenges supplied by the native SDK using the enrolled demo identity.
private final class HostImSigner: PlatformDeviceSigner {
    let identity: Curve25519.Signing.PrivateKey

    /// Restores the signing identity configured for this demo device.
    init(seed: [UInt8]) throws {
        identity = try Curve25519.Signing.PrivateKey(rawRepresentation: Data(seed))
    }

    /// Returns the detached Ed25519 signature for the SDK challenge.
    func signDevice(input: Data) throws -> Data {
        try identity.signature(for: input)
    }
}

/// Immutably transfers message data from the SDK callback worker to the main actor.
private struct TimelineMessage: Identifiable, Sendable {
    let conversation: String
    let id: Int64
    let outgoing: Bool
    let text: String
}

/// Sends typed IM messages and readiness changes from the SDK's callback workers.
private final class HostImListener: ImMessageListener, EventListener {
    private struct Frame: Decodable {
        struct Payload: Decodable {
            struct Vector: Decodable { let connection: String }
            let vector: Vector?
        }

        let payload: Payload?
    }

    private let receive: @Sendable (TimelineMessage) -> Void
    private let state: @Sendable (String) -> Void
    private let historyRequired: @Sendable () -> Void

    /// Stores only callbacks that can safely be invoked from SDK-owned workers.
    init(
        receive: @escaping @Sendable (TimelineMessage) -> Void,
        state: @escaping @Sendable (String) -> Void,
        historyRequired: @escaping @Sendable () -> Void
    ) {
        self.receive = receive
        self.state = state
        self.historyRequired = historyRequired
    }

    /// Copies the message fields used by the timeline.
    func onMessage(message: ImMessageEvent) {
        receive(TimelineMessage(
            conversation: message.conversation, id: message.convSeq, outgoing: message.outgoing,
            text: message.text ?? "此消息没有可显示的文本"
        ))
    }

    /// Surfaces the native overflow signal so history can be refreshed.
    func onHistoryRequired(skipped: UInt64) {
        historyRequired()
    }

    /// Decodes the app-scoped MPUpdate readiness vector.
    func onEvent(eventJson: String) {
        guard let frame = try? JSONDecoder().decode(Frame.self, from: Data(eventJson.utf8)),
              let connection = frame.payload?.vector?.connection else { return }
        state(connection)
    }
}

@MainActor
private final class HostImModel: ObservableObject {
    @Published private(set) var accountID: String?
    @Published private(set) var conversation: PrivateConversation?
    @Published private(set) var connection = "离线"
    @Published private(set) var messages: [TimelineMessage] = []
    @Published private(set) var busy = false
    @Published var notice: String?
    #if MP_HOST_IM_UI_TEST
    @Published private(set) var testSequence: Int64?
    private var fixtureStorage: URL?
    #endif

    private let logger = Logger(subsystem: "co.mp.host-demo", category: "im")
    private var sdk: MpSdk?
    private var session: HostImSession?
    private var generation = UUID()

    /// Requests an approved ticket, binds the configured account and connects to its IM runtime.
    func start(loadConfiguration: () async throws -> HostImConfiguration) async {
        guard !busy, sdk == nil else { return }
        busy = true
        defer { busy = false }
        do {
            let config = try await loadConfiguration()
            let signer = try HostImSigner(seed: config.signerSeed)
            let storage = try storageURL()
            let mpConfig = MpConfig(
                hostKey: config.hostKey, hostSecret: config.hostSecret, baseUrl: config.origin,
                authIssuer: nil, storageRoot: storage.path, deviceId: config.deviceId, platform: "ios",
                devicePublicKey: signer.identity.publicKey.rawRepresentation, virtualFilePrefix: nil,
                im: MpWire2Config(appRef: config.wireAppRef, noisePrivateKey: Data(config.noiseKey))
            )
            let sdk = try await MpSdkBuilder(config: mpConfig, signer: signer).build()
            self.sdk = sdk
            let launch = try await sdk.prepareLaunch(appId: config.appId)
            guard launch.allowed, let ticket = launch.ticket else { throw AppError.launchDenied }
            let session = try await HostImSession.bind(
                sdk: sdk, appID: config.appId, ticket: ticket, hostUserToken: config.hostUserToken
            )
            self.session = session
            let listener = makeListener()
            try await session.subscribe(messageListener: listener, readinessListener: listener)
            accountID = config.imUserId
            try await session.connect()
            notice = nil
            logger.debug("Bound IM session connected")
        } catch {
            await release()
            notice = "初始化 IM 失败，请核对本机分发与账号配置"
            logger.debug("Bound IM session initialization failed")
        }
    }

    /// Reopens Wire2 on the existing bound launch.
    func reconnect() async {
        await run(failure: "重新连接失败") { session in
            try await session.connect()
        }
    }

    /// Pauses Wire2 while keeping the SDK's private-chat outbox and history.
    func disconnect() async {
        await run(failure: "断开连接失败") { session in
            try await session.disconnect()
        }
    }

    /// Loads the selected account's canonical private conversation from the SDK.
    func open(peer: String) async {
        guard let accountID else { return }
        await run(failure: "读取会话失败，请检查对方账号或当前连接") { session in
            let selected = try PrivateConversation(local: accountID, peer: peer.trimmingCharacters(in: .whitespaces))
            if self.conversation != selected {
                self.conversation = selected
                self.messages = []
            }
            let page = try await session.history(conversation: selected.reference)
            self.merge(page.messages.map { message in
                TimelineMessage(
                    conversation: selected.reference, id: message.convSeq, outgoing: message.outgoing,
                    text: message.text ?? "此消息没有可显示的文本"
                )
            })
        }
    }

    /// Reports whether the current input still targets the open conversation.
    func matches(peer: String) -> Bool {
        guard let accountID, let conversation else { return false }
        return (try? PrivateConversation(local: accountID, peer: peer.trimmingCharacters(in: .whitespaces)))
            == conversation
    }

    /// Queues real text and lets the confirmed SDK event populate the timeline.
    func send(_ text: String) async -> Bool {
        guard let conversation else { return false }
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        var queued = false
        await run(failure: "消息入队失败") { session in
            let id = UUIDv7.new()
            try await session.send(conversation: conversation.reference, id: id, text: text)
            #if MP_HOST_IM_UI_TEST
            testSequence = nil
            for _ in 0..<400 {
                if let status = try await session.sendStatus(id: id), status.state == .sent {
                    testSequence = status.convSeq
                    break
                }
                try await Task.sleep(nanoseconds: 20_000_000)
            }
            #endif
            queued = true
            self.notice = "消息已加入发件箱"
        }
        return queued
    }

    /// Releases this window's bound account and drops messages from the previous generation.
    func close() async {
        guard !busy else { return }
        busy = true
        await release()
        busy = false
        notice = nil
    }

    /// Serializes user actions such as reconnect, sending and history.
    private func run(failure: String, work: (HostImSession) async throws -> Void) async {
        guard !busy, let session else { return }
        busy = true
        notice = nil
        defer { busy = false }
        do {
            try await work(session)
        } catch {
            notice = failure
            logger.debug("Bound IM operation failed")
        }
    }

    /// Ignores callbacks from an expired or explicitly closed launch.
    private func makeListener() -> HostImListener {
        let generation = self.generation
        return HostImListener { [weak self] message in
            Task { @MainActor in
                guard let self, self.generation == generation else { return }
                self.merge([message])
            }
        } state: { [weak self] state in
            Task { @MainActor in
                guard let self, self.generation == generation else { return }
                self.connection = ["offline": "离线", "connecting": "连接中", "online": "在线",
                                   "degraded": "连接不稳定"][state] ?? state
            }
        } historyRequired: { [weak self] in
            Task { @MainActor in
                guard let self, self.generation == generation else { return }
                self.notice = "有新消息待补齐，请重新读取会话历史"
            }
        }
    }

    /// Merges history and live deliveries by exact committed sequence.
    private func merge(_ updates: [TimelineMessage]) {
        guard let conversation else { return }
        var ordered = Dictionary(uniqueKeysWithValues: messages.map { ($0.id, $0) })
        for message in updates where message.conversation == conversation.reference {
            ordered[message.id] = message
        }
        messages = Array(ordered.values.sorted { $0.id < $1.id }.suffix(100))
    }

    /// Keeps fixture state scoped to an isolated temporary directory.
    private func storageURL() throws -> URL {
        #if MP_HOST_IM_UI_TEST
        if ProcessInfo.processInfo.environment["MP_HOST_IM_UI_FIXTURE"] != nil {
            let storage = Foundation.FileManager.default.temporaryDirectory
                .appendingPathComponent("HostImFixture-\(UUID().uuidString)", isDirectory: true)
            fixtureStorage = storage
            return storage
        }
        #endif
        return try Foundation.FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        ).appendingPathComponent("HostImDemo", isDirectory: true)
    }

    /// Cancels callbacks first, then releases SDK and UI state.
    private func release() async {
        generation = UUID()
        do {
            try session?.close()
        } catch {
            logger.debug("IM launch close failed")
        }
        do {
            try await sdk?.shutdown()
        } catch {
            logger.debug("IM SDK shutdown failed")
        }
        session = nil
        sdk = nil
        #if MP_HOST_IM_UI_TEST
        if let fixtureStorage {
            try? Foundation.FileManager.default.removeItem(at: fixtureStorage)
            self.fixtureStorage = nil
        }
        testSequence = nil
        #endif
        accountID = nil
        conversation = nil
        connection = "离线"
        messages = []
    }
}
