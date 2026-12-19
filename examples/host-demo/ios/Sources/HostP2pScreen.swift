#if MP_HOST_P2P
import Foundation
import OSLog
import SwiftUI
import UniformTypeIdentifiers
#if canImport(MpSdk)
import MpSdk
#endif

/// Exercises a signed AppSession with the typed native P2P client and mailbox.
struct HostP2pScreen: View {
    @StateObject private var model = HostP2pModel()
    @State private var importConfiguration = false
    @State private var payload = ""
    @FocusState private var editingPayload: Bool

    var body: some View {
        NavigationStack {
            Form {
                Section("宿主会话") {
                    if model.isBound {
                        if let account = model.accountID {
                            LabeledContent("本机账号", value: account)
                        }
                        Button("关闭宿主会话", role: .destructive) { Task { await model.close() } }
                    } else {
                        Button("导入本机配置", action: importHostConfiguration)
                            .accessibilityIdentifier("host-p2p-import")
                    }
                    if let notice = model.notice {
                        Text(notice)
                    }
                }
                if model.isBound {
                    peerControls
                    directControls
                    mailboxControls
                }
            }
            .disabled(model.busy)
            .navigationTitle("宿主 P2P 演示")
            .onChange(of: model.isBound) { _ in payload = "" }
            .toolbar {
                ToolbarItemGroup(placement: .keyboard) {
                    Spacer()
                    Button("完成输入") { editingPayload = false }
                        .accessibilityIdentifier("host-p2p-finish-editing")
                }
            }
            .fileImporter(isPresented: $importConfiguration, allowedContentTypes: [.json]) { result in
                Task {
                    switch result {
                    case .success(let url):
                        await model.start { try HostDemoConfiguration.open(url) }
                    case .failure:
                        model.notice = "无法读取本机配置"
                    }
                }
            }
        }
    }

    /// Uses Files normally and the ephemeral loopback fixture only in the instrumented build.
    private func importHostConfiguration() {
        #if MP_HOST_IM_UI_TEST
        if let endpoint = ProcessInfo.processInfo.environment["MP_HOST_P2P_UI_FIXTURE"] {
            Task { await model.start { try await HostImFixtureConfig.fetch(endpoint, requireImUserId: false) } }
            return
        }
        #endif
        importConfiguration = true
    }

    /// Shows the last completed registration and application-scoped discovery results.
    private var peerControls: some View {
        Section("监听与发现") {
            Button("监听或续期") { Task { await model.listen() } }
            if let registration = model.lastRegistration {
                LabeledContent("最近注册") { Text(registration, style: .time) }
            }
            if let listener = model.listener {
                VStack(alignment: .leading, spacing: 4) {
                    Text("监听端点").font(.caption)
                    Text(verbatim: listener.endpointId)
                        .textSelection(.enabled)
                        .accessibilityIdentifier("host-p2p-listener")
                }
            }
            Button("发现在线设备") { Task { await model.discover() } }
            ForEach(model.peers, id: \.id) { peer in
                Button("连接账号 \(peer.id.accountId) 的设备 \(peer.id.deviceId)") {
                    Task { await model.connect(peer.id) }
                }
                .accessibilityIdentifier("host-p2p-peer-\(peer.id.endpointId)")
            }
            if let peer = model.connectedPeer {
                LabeledContent("当前目标设备", value: String(peer.deviceId))
            }
        }
    }

    /// Sends or drains direct data and distinguishes direct delivery from mailbox fallback.
    private var directControls: some View {
        Section("直连数据") {
            TextField("Base64 密文，最大 64 KiB", text: $payload, axis: .vertical)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .lineLimit(2...4)
                .focused($editingPayload)
                .accessibilityIdentifier("host-p2p-draft")
            Button("发送密文") {
                Task { if await model.send(payload) { payload = "" } }
            }
            .disabled(model.connectedPeer == nil || payload.isEmpty)
            if let receipt = model.delivery {
                VStack(alignment: .leading, spacing: 4) {
                    Text("最近发送").font(.caption)
                    Text(receipt.delivery == .sent ? "已直连送达" : "已存入对方邮箱")
                        .accessibilityIdentifier("host-p2p-delivery")
                }
                Text(verbatim: receipt.traceId).font(.caption).textSelection(.enabled)
                    .accessibilityIdentifier("host-p2p-send-trace")
            }
            Button("接收直连数据") { Task { await model.receive() } }
                .disabled(model.lastRegistration == nil)
            ForEach(model.direct, id: \.traceId) { message in
                payloadRow("直连", trace: message.traceId, data: message.encryptedPayload, sender: message.endpointId)
                    .accessibilityIdentifier("host-p2p-direct-\(message.traceId)")
            }
        }
    }

    /// Pulls and acknowledges in separate actions so the user can inspect the batch first.
    private var mailboxControls: some View {
        Section("离线邮箱") {
            Button("同步邮箱") { Task { await model.syncMailbox() } }
            if !model.mailbox.isEmpty {
                Button("确认处理这 \(model.mailbox.count) 条消息") {
                    Task { await model.acknowledgeMailbox() }
                }
            }
            ForEach(model.mailbox, id: \.itemId) { item in
                payloadRow("邮箱", trace: item.traceId, data: item.encryptedPayload)
                    .accessibilityIdentifier("host-p2p-mailbox-\(item.traceId)")
            }
        }
    }

    /// Expands to selectable canonical Base64 without putting a large blob in every row.
    private func payloadRow(_ label: String, trace: String, data: Data, sender: String? = nil) -> some View {
        DisclosureGroup {
            if let sender {
                VStack(alignment: .leading, spacing: 4) {
                    Text("发送端点").font(.caption)
                    Text(verbatim: sender)
                        .textSelection(.enabled)
                }
            }
            Text(verbatim: data.base64EncodedString())
                .font(.caption.monospaced())
                .textSelection(.enabled)
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: "\(label) \(trace)")
                Text("\(data.count) 字节").font(.caption)
            }
        }
    }
}

/// Serializes UI operations and keeps only the active launch's handles and visible records.
@MainActor
private final class HostP2pModel: ObservableObject {
    @Published private(set) var accountID: String?
    @Published private(set) var busy = false
    @Published private(set) var lastRegistration: Date?
    @Published private(set) var listener: P2pPeerId?
    @Published private(set) var peers: [P2pPeer] = []
    @Published private(set) var connectedPeer: P2pPeerId?
    @Published private(set) var delivery: P2pSendReceipt?
    @Published private(set) var direct: [P2pReceivedMessage] = []
    @Published private(set) var mailbox: [P2pMailboxItem] = []
    @Published var notice: String?

    private var sdk: MpSdk?
    private var session: HostP2pSession?
    private let logger = Logger(subsystem: "co.mp.host-demo", category: "p2p")

    /// A bound launch can expose controls before its listener returns a verified account ID.
    var isBound: Bool { session != nil }

    /// Builds an isolated SDK and admits one app under the imported host account.
    func start(loadConfiguration: () async throws -> HostDemoConfiguration) async {
        guard !busy, sdk == nil else { return }
        busy = true
        defer { busy = false }
        do {
            let config = try await loadConfiguration()
            guard config.nativeAccount != true, let token = config.hostUserToken else {
                throw HostDemoConfigurationError.invalidConfiguration
            }
            let storage = try Foundation.FileManager.default.url(
                for: .applicationSupportDirectory, in: .userDomainMask,
                appropriateFor: nil, create: true
            ).appendingPathComponent("HostP2pDemo", isDirectory: true)
            try Foundation.FileManager.default.createDirectory(at: storage, withIntermediateDirectories: true)
            let sdk = try await config.makeSDK(storage: storage)
            self.sdk = sdk
            session = try await HostP2pSession.bind(
                sdk: sdk, selector: config.appId, hostUserToken: token
            )
            accountID = config.imUserId
            notice = "P2P 宿主会话已绑定"
            logger.debug("Bound P2P session ready")
        } catch {
            if let sdk { try? await sdk.shutdown() }
            sdk = nil
            notice = "初始化 P2P 失败，请核对本机分发与账号配置"
            logger.debug("Bound P2P session initialization failed")
        }
    }

    /// Registers a listener for the current account and records when registration succeeded.
    func listen() async {
        await run(failure: "监听注册失败") { session in
            let peer = try await session.listen()
            listener = peer
            accountID = String(peer.accountId)
            lastRegistration = Date()
            notice = "监听已注册"
        }
    }

    /// Reads the current peer list from the application directory.
    func discover() async {
        await run(failure: "读取在线设备失败") { session in
            peers = try await session.discover()
            notice = "发现 \(peers.count) 台在线设备"
        }
    }

    /// Selects the destination only after the typed connection completes its native handshake.
    func connect(_ peer: P2pPeerId) async {
        await run(failure: "连接失败，请确认对方在线") { session in
            try await session.connect(peer: peer)
            connectedPeer = peer
            delivery = nil
            notice = "已建立直连"
        }
    }

    /// Parses pasted data and records the server-backed delivery disposition and trace.
    func send(_ text: String) async -> Bool {
        guard let bytes = try? HostP2pPayload.decode(text) else {
            notice = "请输入 1 至 65536 字节密文的标准 Base64（包含所需的 = 填充）"
            return false
        }
        return await run(failure: "发送失败，密文仍在输入框") { session in
            delivery = try await session.send(payload: bytes)
            notice = nil
        }
    }

    /// Drains newly arrived direct data and bounds the visible history to twenty messages.
    func receive() async {
        await run(failure: "读取直连数据失败") { session in
            let messages = try await session.receive()
            direct = Array((direct + messages).suffix(20))
            notice = "收到 \(messages.count) 条直连数据"
        }
    }

    /// Pulls the next mailbox batch while leaving its records pending on the server.
    func syncMailbox() async {
        await run(failure: "同步邮箱失败") { session in
            mailbox = try await session.syncMailbox()
            notice = "邮箱返回 \(mailbox.count) 条消息"
        }
    }

    /// Confirms the displayed batch and surfaces records already absent at acknowledgement.
    func acknowledgeMailbox() async {
        await run(failure: "确认邮箱失败，可以重试同一批次") { session in
            let result = try await session.acknowledgeMailbox()
            mailbox = []
            notice = "已确认 \(result.deletedItemIds.count) 条，邮箱已无 \(result.missingItemIds.count) 条"
        }
    }

    /// Closes the exact ticket and stops this demo SDK while clearing account-local UI state.
    func close() async {
        await run(failure: "关闭 P2P 会话失败，可以重试") { session in
            // SDK shutdown also releases the isolated session when its ticket has expired.
            try? session.close()
            if let sdk { try await sdk.shutdown() }
            sdk = nil
            self.session = nil
            accountID = nil
            lastRegistration = nil
            listener = nil
            peers = []
            connectedPeer = nil
            delivery = nil
            direct = []
            mailbox = []
            notice = "宿主会话已关闭"
        }
    }

    /// Prevents overlapping operations and keeps native errors and payloads out of system logs.
    @discardableResult
    private func run(failure: String, operation: (HostP2pSession) async throws -> Void) async -> Bool {
        guard !busy, let session else { return false }
        busy = true
        defer { busy = false }
        do {
            try await operation(session)
            logger.debug("Bound P2P operation succeeded")
            return true
        } catch {
            notice = failure
            logger.debug("Bound P2P operation failed")
            return false
        }
    }
}
#endif
