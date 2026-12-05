import Foundation
import OSLog
import SwiftUI
import UniformTypeIdentifiers
#if canImport(MpSdk)
import MpSdk
#endif

@main
struct HostImDemoApp: App {
    private enum Tab: Hashable { case miniapp, im, p2p }
    @UIApplicationDelegateAdaptor(HostImNotifications.self) private var notifications
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var model = HostImModel()
    @State private var selection: Tab = .miniapp

    /// Creates one demo model for this app window.
    var body: some Scene {
        WindowGroup {
            TabView(selection: $selection) {
                DiminaLaunchScreen()
                    .tag(Tab.miniapp)
                    .tabItem { Label("本地小程序", systemImage: "square.grid.2x2") }
                HostImScreen(model: model, notifications: notifications)
                    .tag(Tab.im)
                    .tabItem { Label("IM", systemImage: "bubble.left.and.bubble.right") }
                #if MP_HOST_P2P
                HostP2pScreen()
                    .tag(Tab.p2p)
                    .tabItem { Label("P2P", systemImage: "point.3.connected.trianglepath.dotted") }
                #endif
            }
            .onReceive(notifications.$openedReference.compactMap { $0 }) { _ in
                Task { @MainActor in
                    guard let reference = notifications.takeOpenedReference() else { return }
                    selection = .im
                    model.openNotification(reference)
                }
            }
            .onReceive(notifications.$deviceToken.compactMap { $0 }) { token in
                model.updateNotificationToken(token)
            }
            .onReceive(notifications.$registrationFailed.filter { $0 }) { _ in
                model.notice = "APNs 注册失败，请检查应用签名配置"
            }
            .onChange(of: scenePhase) { phase in
                if phase == .background { model.suspendForBackground() }
            }
        }
    }
}

private struct HostImScreen: View {
    @ObservedObject var model: HostImModel
    let notifications: HostImNotifications
    @StateObject private var consent = NativeConsentPresenter()
    @State private var importConfiguration = false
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
                        Button("启用系统通知") { Task { await model.enableNotifications(notifications) } }
                            .accessibilityIdentifier("host-im-enable-notifications")
                        Button("关闭宿主会话", role: .destructive) { Task { await model.close() } }
                        if model.nativeAccount {
                            Button("退出账号", role: .destructive) { Task { await model.signOut() } }
                        }
                    } else {
                        Button("导入本机配置") {
                            #if MP_HOST_IM_UI_TEST
                            if let endpoint = ProcessInfo.processInfo.environment["MP_HOST_SDK_PERF_FIXTURE"] {
                                Task { await model.measureHostSdk(endpoint) }
                                return
                            }
                            if let endpoint = ProcessInfo.processInfo.environment["MP_HOST_IM_UI_FIXTURE"] {
                                Task { await model.start(consent: consent) { try await HostImFixtureConfig.fetch(endpoint) } }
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
                        TextField("对方 IM 账号", text: $model.peer)
                            .keyboardType(.numberPad)
                            .accessibilityIdentifier("host-im-peer")
                        Button("打开会话并读取历史") { Task { await model.open(peer: model.peer) } }
                        if let conversation = model.conversation, model.matches(peer: model.peer) {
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
            .onChange(of: model.accountID) { _ in draft = "" }
            .sheet(item: $model.nativePrompt) { NativeAccountSheet(prompt: $0) }
            .overlay { NativeConsentOverlay(presenter: consent) }
            .fileImporter(isPresented: $importConfiguration, allowedContentTypes: [.json]) { result in
                Task {
                    switch result {
                    case .success(let url):
                        await model.start(consent: consent) { try HostDemoConfiguration.open(url) }
                    case .failure: model.notice = "无法读取本机配置"
                    }
                }
            }
        }
    }
}

private enum AppError: Error {
    case launchDenied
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
    @Published private(set) var nativeAccount = false
    @Published var peer = ""
    @Published var notice: String?
    @Published var nativePrompt: NativeAccountPrompt?
    #if MP_HOST_IM_UI_TEST
    @Published private(set) var testSequence: Int64?
    private var fixtureStorage: URL?
    #endif

    private let logger = Logger(subsystem: "co.mp.host-demo", category: "im")
    private var sdk: MpSdk?
    private var session: HostImSession?
    private var generation = UUID()
    private var pendingNotification: String?
    private var pendingSuspension = false
    private var notificationToken: String?
    private var pendingRegistration = false

    #if MP_HOST_IM_UI_TEST
    /// Runs the signed performance probe on the normal demo screen in test builds.
    func measureHostSdk(_ endpoint: String) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            try await HostSdkPerformance.run(endpoint)
            notice = "SDK 性能已测量"
        } catch {
            notice = "SDK 性能测量失败"
            logger.error("SDK performance probe failed")
        }
    }
    #endif

    /// Requests an approved ticket, binds the configured account and connects to its IM runtime.
    func start(consent: PlatformConsentUi, loadConfiguration: () async throws -> HostDemoConfiguration) async {
        guard !busy, sdk == nil else { return }
        busy = true
        defer { finishOperation() }
        do {
            let config = try await loadConfiguration()
            let storage = try storageURL()
            let sdk = try await config.makeSDK(storage: storage, consent: consent)
            self.sdk = sdk
            let launch = try await sdk.prepareLaunch(appId: config.appId)
            guard launch.allowed, let ticket = launch.ticket else { throw AppError.launchDenied }
            let session: HostImSession
            if config.nativeAccount == true {
                let binder = MpNativeAccountBinder(sdk: sdk)
                let app = try await binder.bind(appID: config.appId, ticket: ticket) { self.nativePrompt = $0 }
                session = HostImSession(sdk: sdk, app: app, appID: config.appId, ticket: ticket, interactiveConsent: true)
            } else if let token = config.hostUserToken {
                session = try await HostImSession.bind(sdk: sdk, appID: config.appId, ticket: ticket, hostUserToken: token)
            } else {
                throw HostDemoConfigurationError.invalidConfiguration
            }
            self.session = session
            nativeAccount = config.nativeAccount == true
            let listener = makeListener()
            try await session.subscribe(messageListener: listener, readinessListener: listener)
            try await session.connect()
            accountID = try session.userID()
            pendingRegistration = notificationToken != nil
            notice = nil
            logger.debug("Bound IM session connected")
        } catch NativeAccountError.Platform(9003) {
            await release()
            notice = "已取消登录或授权"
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

    /// Opts in to system alerts independently of the provider token callback.
    func enableNotifications(_ notifications: HostImNotifications) async {
        await run(failure: "无法获取系统通知权限") { _ in
            let enabled = try await notifications.enable()
            self.notice = enabled ? "系统通知已启用" : "系统通知权限未开启"
            self.pendingRegistration = enabled && self.notificationToken != nil
        }
    }

    /// Remembers the device token for the current or next bound account.
    func updateNotificationToken(_ token: String) {
        guard token != notificationToken else { return }
        notificationToken = token
        pendingRegistration = true
        continuePendingWork()
    }

    /// Allows the app's offline delivery path to run after the window is backgrounded.
    func suspendForBackground() {
        guard session != nil else { return }
        pendingSuspension = true
        continuePendingWork()
    }

    /// Keeps the most recent tap until the bound IM session can open it.
    func openNotification(_ reference: String) {
        pendingNotification = reference
        continuePendingWork()
    }

    /// Runs one queued lifecycle or notification operation on the active bound session.
    private func continuePendingWork() {
        guard !busy, let session, let accountID else { return }
        if pendingSuspension {
            pendingSuspension = false
            busy = true
            Task {
                defer { finishOperation() }
                do { try await session.disconnect() }
                catch { logger.debug("Unable to suspend the background IM transport") }
            }
        } else if let reference = pendingNotification {
            pendingNotification = nil
            busy = true
            Task {
                defer { finishOperation() }
                do {
                    guard let counterpart = try await session.resolveNotification(reference) else {
                        notice = "该通知对应的会话不可用"
                        return
                    }
                    try await loadHistory(peer: counterpart, account: accountID, session: session)
                    peer = counterpart
                    notice = "已打开通知中的私聊"
                } catch {
                    notice = "无法打开通知中的私聊"
                    logger.debug("Bound IM notification could not be opened")
                }
            }
        } else if pendingRegistration, let notificationToken {
            pendingRegistration = false
            busy = true
            Task {
                defer { finishOperation() }
                do { try await session.registerPushToken(notificationToken) }
                catch { notice = "IM 通知设备登记失败，请重新启用系统通知" }
            }
        }
    }

    /// Clears the activity guard before another queued operation starts.
    private func finishOperation() {
        busy = false
        continuePendingWork()
    }

    /// Loads the selected account's canonical private conversation from the SDK.
    func open(peer: String) async {
        guard let accountID else { return }
        await run(failure: "读取会话失败，请检查对方账号或当前连接") { session in
            try await self.loadHistory(peer: peer.trimmingCharacters(in: .whitespaces), account: accountID, session: session)
        }
    }

    /// Loads the verified history and uses the same timeline for taps and manual peer selection.
    private func loadHistory(peer: String, account: String, session: HostImSession) async throws {
        let selected = try PrivateConversation(local: account, peer: peer)
        if conversation != selected {
            conversation = selected
            messages = []
        }
        let page = try await session.history(conversation: selected.reference)
        merge(page.messages.map { message in
            TimelineMessage(conversation: selected.reference, id: message.convSeq, outgoing: message.outgoing,
                            text: message.text ?? "此消息没有可显示的文本")
        })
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

    /// Revokes the native device account before releasing the host's IM resources.
    func signOut() async {
        guard !busy, nativeAccount, let sdk else { return }
        busy = true
        defer { busy = false }
        let warning: String?
        do {
            try await sdk.onHostLogout()
            warning = nil
        } catch {
            warning = "本机会话已清除，请核对服务端退出状态"
        }
        await release()
        notice = warning
    }

    /// Serializes user actions such as reconnect, sending and history.
    private func run(failure: String, work: (HostImSession) async throws -> Void) async {
        guard !busy, let session else { return }
        busy = true
        notice = nil
        defer { finishOperation() }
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
        peer = ""
        pendingNotification = nil
        pendingSuspension = false
        pendingRegistration = false
        nativeAccount = false
        conversation = nil
        connection = "离线"
        messages = []
    }
}
