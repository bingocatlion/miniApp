import SwiftUI
import MpSdk
import Foundation
import AVFoundation

@MainActor
class SDKViewModel: ObservableObject {
    private static let p2pAutoDiscoveryEndpoint = "uak-p2p://auto-discovery"
    // SDK Components
    private var sdkClient: SdkClient?
    private var authManager: AuthManager?
    private var fileManager: MpSdk.FileManager?
    private var messagingClient: MessagingClient?
    private var p2pChatService: P2pChatService?
    private var p2pChatTask: Task<Void, Never>?
    private var p2pDiscoveryService: P2pDiscoveryService?
    private var lanDiscoveryTask: Task<Void, Never>?
    private var p2pAutoDiscoveryMode = false
    private var p2pLocalAppId: Int64 = 0
    private var p2pLanDiscoveredPeersByAccount: [Int64: [String: Any]] = [:]
    
    // Published Properties
    @Published var isSDKReady = false
    @Published var isAuthenticated = false
    @Published private(set) var isAuthInProgress = false
    @Published var currentToken: String?
    @Published var uploadProgress: Double = 0.0
    @Published var cacheSize: UInt64 = 0
    @Published var isConnected = false
    @Published var connectionStateText = "Disconnected"
    @Published var p2pServerUrl = ""
    @Published var p2pAppId = "1"
    @Published var p2pLocalAccountIdText = "7001"
    @Published var p2pLocalDeviceIdText = "1"
    @Published var p2pRecipientUserId = "7001"
    @Published var p2pMessageText = "Hello from iOS P2P demo"
    @Published var p2pLanDiscoveryStatus = "LAN discovery stopped"
    @Published var p2pLanDiscoveryPeers: [String] = []
    @Published var p2pLanDiscoveryUpdates: [String] = []
    @Published var p2pRuntimeStatus = "iOS runtime not initialized"
    @Published var messages: [Message] = []
    @Published var statusMessage = "P2P auto-discovery ready; no backend URL required"
    @Published var e2eeChatId: String = "8801"
    @Published var e2eePrimaryPeerUserId: String = "7001"
    @Published var e2eeBackupPeerUserId: String = "7002"
    @Published var animationStatus: String = "TGS player not loaded"
    @Published var animationCacheStats: String = "-"
    @Published var animationRenderedFrames: Int = 0
    @Published var webmEmojiStatus: String = "WebM custom emoji ready"
    @Published var webmEmojiRenderedFrames: Int = 0
    @Published var nativeVideoCompressionStatus: String = "Native video compression/transcode demo ready"
    @Published var nativeVideoPlaybackUrl: URL?
    @Published var nativeVideoPlaybackTitle: String = "No generated video"
    @Published var nativeVideoQuality: String = "medium"
    @Published var nativeVideoResolutionPreset: String = "720p"
    @Published var sdkFfmpegVideoStatus: String = "SDK linked FFmpeg video editor demo ready"
    @Published var sdkFfmpegPlaybackUrl: URL?
    @Published var sdkFfmpegPlaybackTitle: String = "No SDK FFmpeg output"
    @Published var fileResourceStatus: String = "Ready. Start with Prepare Cache."
    @Published var fileResourceSummary: String = "local fileId: -\nserver fileId: -\nusable path: -\nvideo id: -\ncover id: -"
    @Published var isAnimationVisible = true

    let animationPlayerController = MpAnimationPlayerController()
    let webmEmojiPlayerController = MpWebmEmojiPlayerController()
    private var nativeVideoCompressionHandle: MpNativeVideoCompressionHandle?
    private var webmDemoFileManager: MpSdk.FileManager?
    private var fileResourceFacade: MpFileResourceFacade?
    private var demoPreparedFileId: String?
    private var demoUploadedServerFileId: String?
    private var demoVideoServerFileId: String?
    private var demoCoverServerFileId: String?
    private var demoUsablePath: String?
    private var demoMediaCoverPath: String?
    private var animationRenderedFrameCounter = 0
    private var webmEmojiRenderedFrameCounter = 0
    private var lastAnimationStatusFrameTime = Date.distantPast
    private var lastWebmStatusFrameTime = Date.distantPast
    private var isLoadingWebmEmoji = false
    private var appLifecycleUpdate: Task<Void, Never>?
    
    // Progress Listener
    private var progressListener: ProgressListenerImpl?
    
    // Message and Connection Listeners
    private var messageListener: MessageListenerImpl?
    private var connectionListener: ConnectionStateListenerImpl?
    
    init() {
        setupListeners()
        setupAnimationPlayer()
        initializeP2pRuntime()
    }

    func initializeP2pRuntime() {
        let status = MpIOSRuntime.initialize()
        p2pRuntimeStatus = status.isReadyForLanDiscovery
            ? "iOS runtime ready for LAN discovery"
            : "iOS runtime warning: \(status.error ?? "unknown")"
    }

    func handleAppBackground() {
        enqueueAppLifecycleUpdate(background: true)
    }

    func handleAppForeground() {
        enqueueAppLifecycleUpdate(background: false)
    }

    /// Applies scene transitions in the order SwiftUI delivers them.
    private func enqueueAppLifecycleUpdate(background: Bool) {
        guard let sdkClient else { return }
        let previous = appLifecycleUpdate
        appLifecycleUpdate = Task { [weak self] in
            await previous?.value
            do {
                if background {
                    try await sdkClient.onAppBackground()
                } else {
                    try await sdkClient.onAppForeground()
                }
            } catch {
                let phase = background ? "Background" : "Foreground"
                self?.statusMessage = "\(phase) lifecycle hook failed: \(error.localizedDescription)"
            }
        }
    }
    
    private func setupListeners() {
        progressListener = ProgressListenerImpl { [weak self] current, total in
            DispatchQueue.main.async {
                self?.uploadProgress = total > 0 ? Double(current) / Double(total) : 0.0
            }
        }
        
        messageListener = MessageListenerImpl { [weak self] message in
            DispatchQueue.main.async {
                self?.messages.append(message)
                // Keep only the last 10 messages
                if self?.messages.count ?? 0 > 10 {
                    self?.messages.removeFirst()
                }
            }
        }
        
        connectionListener = ConnectionStateListenerImpl { [weak self] state in
            DispatchQueue.main.async {
                self?.updateConnectionState(state)
            }
        }
    }

    private func setupAnimationPlayer() {
        animationPlayerController.onFrame = { [weak self] _, frameIndex in
            DispatchQueue.main.async {
                guard let self else { return }
                self.animationRenderedFrameCounter += 1
                let now = Date()
                if now.timeIntervalSince(self.lastAnimationStatusFrameTime) >= 0.25,
                   self.animationStatus.hasPrefix("Loaded") || self.animationStatus == "Playing" || self.animationStatus == "Visible" || self.animationStatus.hasPrefix("TGS frame rendered") {
                    self.lastAnimationStatusFrameTime = now
                    self.animationRenderedFrames = self.animationRenderedFrameCounter
                    self.animationStatus = "TGS frame rendered: \(frameIndex), total=\(self.animationRenderedFrameCounter)"
                }
            }
        }
        animationPlayerController.onStatusChanged = { [weak self] status in
            DispatchQueue.main.async {
                self?.animationStatus = status
            }
        }
        webmEmojiPlayerController.onFrame = { [weak self] _, frameIndex in
            DispatchQueue.main.async {
                guard let self else { return }
                self.webmEmojiRenderedFrameCounter += 1
                let now = Date()
                if self.webmEmojiRenderedFrames == 0 || now.timeIntervalSince(self.lastWebmStatusFrameTime) >= 0.25 {
                    self.lastWebmStatusFrameTime = now
                    self.webmEmojiRenderedFrames = self.webmEmojiRenderedFrameCounter
                    self.webmEmojiStatus = "WebM frame rendered: \(frameIndex), total=\(self.webmEmojiRenderedFrameCounter)"
                }
            }
        }
        webmEmojiPlayerController.onStatusChanged = { [weak self] status in
            DispatchQueue.main.async {
                self?.webmEmojiStatus = status
            }
        }
    }
    
    func initializeSDK() async {
        let config = SdkConfig(
            appId: 1,
            invokeLayer: 0,
            apiEndpoint: "https://api.example.com",
            storagePath: nil,
            cacheSizeLimit: 50 * 1024 * 1024, // 50MB
            chunkSize: 512 * 1024, // 512KB
            enableAutoRetry: true,
            maxConcurrentUploads: 2,
            maxConcurrentDownloads: 2,
            messagingServerUrl: nil,
            maxMessageHistorySize: 1000,
            reconnectMaxAttempts: 5,
            reconnectDelayMs: 1_000,
            deviceName: "iOS Demo",
            systemVersion: "iOS",
            appVersion: "example",
            deviceId: nil,
            refreshBeforeExpirySecs: 300,
            connectTimeoutSecs: 30,
            requestTimeoutSecs: 30,
            fileOperationTimeoutSecs: 60,
            authTimeoutSecs: 30,
            messagingTimeoutSecs: 30,
            debugLogging: true,
            enableMetrics: false,
            enableCrashReporting: false,
            preferredStorageBackend: .sqlite,
            fileTransportMode: .auto,
            fileTransferConnections: .init(
                maxConnectionsPerDevice: 4,
                idleTimeoutMs: 30_000,
                requestTimeoutMs: 300_000
            ),
            storageEncryptionKeySize: 256,
            enableStorageCompression: false,
            maxRetryAttempts: 3,
            retryDelayMs: 1_000,
            enableNetworkCaching: true,
            networkCacheSizeLimit: 10 * 1024 * 1024,
            verifySslCertificates: true,
            trustedCaCertificates: nil,
            enableCertificatePinning: false,
            legacySecretChatEnabled: false,
            allowPlaceholderRpcTransport: true
        )
        
        do {
            let sdkClient = createClient(config: config)
            try await sdkClient.initialize()

            let authManager = try await sdkClient.getAuthManager()
            let fileManager = try await sdkClient.getFileManager()
            let fileResourceFacade = await MpFileResourceFacade(fileManager: fileManager)
            try Task.checkCancellation()
            let messagingClient = try await MessagingClient.create(
                apiEndpoint: config.messagingServerUrl ?? config.apiEndpoint,
                authManager: authManager
            )

            self.sdkClient = sdkClient
            self.authManager = authManager
            self.fileManager = fileManager
            self.fileResourceFacade = fileResourceFacade
            self.messagingClient = messagingClient

            // Set up messaging listeners
            await messagingClient.setMessageListener(listener: messageListener)
            await messagingClient.setConnectionStateListener(listener: connectionListener)

            isSDKReady = await sdkClient.isReady()
            await updateCacheSize()
            statusMessage = "SDK initialized successfully"
            
        } catch {
            statusMessage = "Failed to initialize SDK: \(error.localizedDescription)"
        }
    }
    
    // MARK: - Authentication Methods
    
    func login(username: String, password: String) async {
        guard let authManager = authManager, !isAuthInProgress else { return }
        isAuthInProgress = true
        defer { isAuthInProgress = false }
        
        do {
            try await authManager.login(username: username, password: password)
            await updateAuthState()
            statusMessage = "Login successful"
        } catch {
            statusMessage = "Login failed: \(error.localizedDescription)"
        }
    }
    
    func logout() async {
        guard let authManager = authManager, !isAuthInProgress else { return }
        isAuthInProgress = true
        defer { isAuthInProgress = false }
        
        do {
            try await authManager.logout()
            await updateAuthState()
            statusMessage = "Logout successful"
        } catch {
            statusMessage = "Logout failed: \(error.localizedDescription)"
        }
    }
    
    func refreshToken() async {
        guard let authManager = authManager, !isAuthInProgress else { return }
        isAuthInProgress = true
        defer { isAuthInProgress = false }
        
        do {
            try await authManager.refreshToken()
            await updateAuthState()
            statusMessage = "Token refreshed"
        } catch {
            statusMessage = "Token refresh failed: \(error.localizedDescription)"
        }
    }
    
    private func updateAuthState() async {
        let status = await authManager?.getAuthStatus()
        isAuthenticated = status == .authenticated
        currentToken = await authManager?.getAccessToken()
    }
    
    // MARK: - File Operations Methods
    
    func uploadFile(filename: String) async {
        guard let fileManager = fileManager else { return }
        
        let testData = Data("Hello, Owl SDK! This is test content for \(filename).".utf8)
        uploadProgress = 0.0
        
        do {
            let uploadId = try await fileManager.uploadLargeFile(
                fileData: testData,
                filename: filename,
                progressListener: progressListener
            )
            statusMessage = "File uploaded successfully: \(uploadId)"
        } catch {
            statusMessage = "Upload failed: \(error.localizedDescription)"
            uploadProgress = 0.0
        }
    }
    
    func downloadFile(fileId: String) async {
        guard let fileManager = fileManager else { return }
        
        do {
            let data = try await fileManager.downloadFile(
                fileId: fileId,
                progressListener: progressListener
            )
            statusMessage = "File downloaded successfully: \(data.count) bytes"
        } catch {
            statusMessage = "Download failed: \(error.localizedDescription)"
        }
    }
    
    func clearCache() async {
        await fileManager?.clearCache()
        await updateCacheSize()
        statusMessage = "Cache cleared"
    }
    
    private func updateCacheSize() async {
        cacheSize = await fileManager?.getCacheSize() ?? 0
    }

    func prepareLocalCacheDemo() async {
        do {
            fileResourceStatus = "Preparing local SDK cache..."
            let url = try writeDemoCacheFile(
                filename: "cache-first-demo.txt",
                content: "iOS cache-first demo \(Date().timeIntervalSince1970)"
            )
            let json = try await ensureFileResourceFacade().prepareLocalFileFromUrlJson(
                url: url,
                mimeType: "text/plain"
            )
            demoPreparedFileId = try jsonString(json, key: "file_id")
            demoUsablePath = try jsonString(json, key: "local_path")
            fileResourceStatus = "Cache ready"
            updateFileResourceSummary()
        } catch {
            fileResourceStatus = "Prepare cache failed: \(error.localizedDescription)"
        }
    }

    func prepareAndUploadFileDemo() async {
        do {
            fileResourceStatus = "Preparing cache, then uploading..."
            let url = try writeDemoCacheFile(
                filename: "upload-demo.txt",
                content: "iOS upload demo \(Date().timeIntervalSince1970)"
            )
            let json = try await ensureFileResourceFacade().prepareAndUploadFileFromUrlJson(
                url: url,
                mimeType: "text/plain",
                uploadOptionsJson: #"{"cache_security_policy":"PlaintextCache"}"#,
                progressListener: progressListener
            )
            demoPreparedFileId = try jsonString(json, key: "local_file_id")
            demoUploadedServerFileId = try jsonString(json, key: "server_file_id")
            demoUsablePath = nil
            fileResourceStatus = "Upload ready"
            updateFileResourceSummary()
        } catch {
            fileResourceStatus = "Prepare + upload failed: \(error.localizedDescription)"
        }
    }

    func resolveUsablePathDemo() async {
        guard let fileId = demoUploadedServerFileId ?? demoPreparedFileId else {
            fileResourceStatus = "Prepare or upload a file first."
            return
        }
        do {
            fileResourceStatus = "Resolving usable path..."
            let json = try await ensureFileResourceFacade().getOrPrepareFileJson(
                fileId: fileId,
                optionsJson: #"{"variant":{"kind":"original"}}"#,
                progressListener: progressListener
            )
            demoUsablePath = try jsonString(json, key: "local_path")
            fileResourceStatus = "Usable path ready"
            updateFileResourceSummary()
        } catch {
            fileResourceStatus = "Get usable path failed: \(error.localizedDescription)"
        }
    }

    func prepareAndUploadVideoDemo() async {
        do {
            fileResourceStatus = "Uploading cover first, then video..."
            let coverUrl = try writeDemoCacheFile(
                filename: "demo-cover.jpg",
                content: "iOS cover \(Date().timeIntervalSince1970)"
            )
            let videoUrl = try writeDemoCacheFile(
                filename: "demo-video.mp4",
                content: "iOS video \(Date().timeIntervalSince1970)"
            )
            let json = try await ensureFileResourceFacade().prepareAndUploadVideoWithCoverJson(
                videoUrl: videoUrl,
                coverUrl: coverUrl,
                optionsJson: #"{"cover":{"cover_time_ms":0,"cover_quality":78,"cover_format":"jpg","cover_source":"app"},"transcode":null}"#,
                progressListener: progressListener
            )
            let object = try jsonObject(json)
            guard let video = object["video"] as? [String: Any],
                  let cover = object["cover"] as? [String: Any],
                  let videoFileId = video["server_file_id"] as? String,
                  let coverFileId = cover["server_file_id"] as? String else {
                throw FileResourceDemoError.missingJsonField("video.server_file_id or cover.server_file_id")
            }
            demoVideoServerFileId = videoFileId
            demoCoverServerFileId = coverFileId
            demoUploadedServerFileId = videoFileId
            fileResourceStatus = "Video workflow ready"
            updateFileResourceSummary()
        } catch {
            fileResourceStatus = "Video + cover upload failed: \(error.localizedDescription)"
        }
    }

    func resolveMediaDemo() async {
        guard let fileId = demoVideoServerFileId ?? demoUploadedServerFileId ?? demoPreparedFileId else {
            fileResourceStatus = "Upload a video or file first."
            return
        }
        do {
            fileResourceStatus = "Resolving media resource..."
            let json = try await ensureFileResourceFacade().getOrPrepareMediaJson(
                fileId: fileId,
                optionsJson: #"{"primary":{"kind":"original"},"cover":{"quality":78}}"#,
                progressListener: progressListener
            )
            let object = try jsonObject(json)
            demoUsablePath = (object["primary"] as? [String: Any])?["local_path"] as? String
            demoMediaCoverPath = (object["cover"] as? [String: Any])?["local_path"] as? String
            fileResourceStatus = "Media ready"
            updateFileResourceSummary()
        } catch {
            fileResourceStatus = "Get media failed: \(error.localizedDescription)"
        }
    }

    private func ensureFileResourceFacade() async throws -> MpFileResourceFacade {
        if let fileResourceFacade {
            return fileResourceFacade
        }
        guard let fileManager else {
            throw FileResourceDemoError.sdkNotInitialized
        }
        let facade = await MpFileResourceFacade(fileManager: fileManager)
        try Task.checkCancellation()
        guard self.fileManager === fileManager else {
            throw FileResourceDemoError.sdkNotInitialized
        }
        if let fileResourceFacade {
            return fileResourceFacade
        }
        fileResourceFacade = facade
        return facade
    }

    private func writeDemoCacheFile(filename: String, content: String) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(filename)
        try Data(content.utf8).write(to: url, options: .atomic)
        return url
    }

    private func jsonObject(_ value: String) throws -> [String: Any] {
        guard let data = value.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw FileResourceDemoError.invalidJson
        }
        return object
    }

    private func jsonString(_ json: String, key: String) throws -> String {
        guard let value = try jsonObject(json)[key] as? String, !value.isEmpty else {
            throw FileResourceDemoError.missingJsonField(key)
        }
        return value
    }

    private func updateFileResourceSummary() {
        fileResourceSummary = [
            "local fileId: \(demoPreparedFileId ?? "-")",
            "server fileId: \(demoUploadedServerFileId ?? "-")",
            "usable path: \(demoUsablePath ?? "-")",
            "video id: \(demoVideoServerFileId ?? "-")",
            "cover id: \(demoCoverServerFileId ?? "-")",
            "media cover path: \(demoMediaCoverPath ?? "-")",
        ].joined(separator: "\n")
    }
    
    // MARK: - Messaging Methods

    /// Rebuilds the chat session after any queued action.
    func rebuildP2pMessagingClient() {
        enqueueP2pChat { await $0.rebuildP2pMessagingClientNow() }
    }

    /// Connects the configured chat session.
    func connect() {
        enqueueP2pChat { await $0.connectNow() }
    }

    /// Stops the active session and clears its connection state.
    func disconnect() {
        enqueueP2pChat { await $0.disconnectNow() }
    }

    /// Retains the submitted text and recipient while the chat worker is busy.
    func sendMessage(content: String, recipient: String) {
        enqueueP2pChat { await $0.sendMessageNow(content: content, recipient: recipient) }
    }

    /// Waits for the active session's next inbox batch.
    func refreshP2pInbox() {
        enqueueP2pChat { await $0.refreshP2pInboxNow() }
    }

    /// Preserves the order of chat actions across suspension points.
    private func enqueueP2pChat(_ operation: @escaping @MainActor (SDKViewModel) async -> Void) {
        let previous = p2pChatTask
        p2pChatTask = Task { [weak self] in
            await previous?.value
            guard let self else { return }
            await operation(self)
        }
    }

    /// Replaces the current chat transport with one using the example's configuration.
    private func rebuildP2pMessagingClientNow() async {
        let endpointOverride = p2pServerUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let appId = Int64(p2pAppId.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            statusMessage = "Invalid P2P app ID"
            return
        }
        guard let localAccountId = p2pLocalAccountIdValue(),
              let localDeviceId = p2pLocalDeviceIdValue() else {
            statusMessage = "Invalid local P2P account or device ID"
            return
        }
        let endpoint = endpointOverride.isEmpty ? Self.p2pAutoDiscoveryEndpoint : endpointOverride

        let config = SdkConfig(
            appId: appId,
            invokeLayer: 0,
            apiEndpoint: endpoint,
            storagePath: nil,
            cacheSizeLimit: 50 * 1024 * 1024,
            chunkSize: 512 * 1024,
            enableAutoRetry: true,
            maxConcurrentUploads: 2,
            maxConcurrentDownloads: 2,
            messagingServerUrl: endpoint,
            maxMessageHistorySize: 1000,
            reconnectMaxAttempts: 5,
            reconnectDelayMs: 1_000,
            deviceName: "iOS P2P Demo",
            systemVersion: "iOS",
            appVersion: "example",
            deviceId: nil,
            refreshBeforeExpirySecs: 300,
            connectTimeoutSecs: 30,
            requestTimeoutSecs: 30,
            fileOperationTimeoutSecs: 60,
            authTimeoutSecs: 30,
            messagingTimeoutSecs: 30,
            debugLogging: true,
            enableMetrics: false,
            enableCrashReporting: false,
            preferredStorageBackend: .sqlite,
            fileTransportMode: .auto,
            fileTransferConnections: .init(
                maxConnectionsPerDevice: 4,
                idleTimeoutMs: 30_000,
                requestTimeoutMs: 300_000
            ),
            storageEncryptionKeySize: 256,
            enableStorageCompression: false,
            maxRetryAttempts: 3,
            retryDelayMs: 1_000,
            enableNetworkCaching: true,
            networkCacheSizeLimit: 10 * 1024 * 1024,
            verifySslCertificates: true,
            trustedCaCertificates: nil,
            enableCertificatePinning: false,
            legacySecretChatEnabled: false,
            allowPlaceholderRpcTransport: true
        )

        do {
            await messagingClient?.disconnect()
            try? await p2pChatService?.stop()
            p2pChatService = nil
            p2pAutoDiscoveryMode = false
            if endpoint == Self.p2pAutoDiscoveryEndpoint {
                messagingClient = nil
                let p2p = P2pChatService(appId: appId, accountId: localAccountId, deviceId: localDeviceId, endpointId: "ios-demo")
                do {
                    try await p2p.start()
                    try p2p.advertiseLocalPeer(discoveryScope: "demo-room-\(appId)")
                } catch {
                    try? await p2p.stop()
                    throw error
                }
                p2pChatService = p2p
                p2pLocalAppId = appId
                p2pAutoDiscoveryMode = true
                messages.removeAll()
                isSDKReady = true
                let capability = p2p.capability()
                connectionStateText = "Auto discovery running"
                statusMessage = "P2P auto-discovery running: appId=\(appId) account=\(localAccountId) device=\(localDeviceId) direct=\(capability.directP2pSupported) relay=\(capability.relaySupported) ticket=\(p2p.localEndpointTicket()) backend=not used"
                return
            }
            let client = createClient(config: config)
            try await client.initialize()
            sdkClient = client
            authManager = try await client.getAuthManager()
            fileManager = try await client.getFileManager()
            fileResourceFacade = nil
            guard let authManager else {
                statusMessage = "P2P auth manager unavailable"
                return
            }
            let messagingClient = try await MessagingClient.create(apiEndpoint: endpoint, authManager: authManager)
            await messagingClient.setMessageListener(listener: messageListener)
            await messagingClient.setConnectionStateListener(listener: connectionListener)
            self.messagingClient = messagingClient
            messages.removeAll()
            isSDKReady = await client.isReady()
            statusMessage = "P2P client ready: appId=\(appId), endpoint=\(endpoint)"
        } catch {
            statusMessage = "Failed to rebuild P2P client: \(error.localizedDescription)"
        }
    }

    /// Starts the chat connection using the selected transport.
    private func connectNow() async {
        if messagingClient == nil && !p2pAutoDiscoveryMode {
            await rebuildP2pMessagingClientNow()
        }

        if p2pAutoDiscoveryMode {
            guard let p2p = p2pChatService else {
                statusMessage = "P2P auto-discovery service unavailable"
                return
            }
            isConnected = true
            let capability = p2p.capability()
            connectionStateText = "Auto discovery running"
            statusMessage = "P2P auto-discovery running: direct=\(capability.directP2pSupported) relay=\(capability.relaySupported) ticket=\(p2p.localEndpointTicket()) backend=not used"
            return
        }

        guard let messagingClient = messagingClient else {
            statusMessage = "P2P messaging client unavailable"
            return
        }

        do {
            try await messagingClient.connect()
            statusMessage = "Connecting to P2P messaging service..."
        } catch {
            statusMessage = "Connection failed: \(error.localizedDescription)"
        }
    }

    /// Waits for the P2P chat endpoint to close before clearing its handle.
    private func disconnectNow() async {
        await messagingClient?.disconnect()
        try? await p2pChatService?.stop()
        p2pChatService = nil
        p2pAutoDiscoveryMode = false
        isConnected = false
        connectionStateText = "Disconnected"
        statusMessage = "Disconnected from P2P messaging service"
    }

    /// Resolves the recipient and waits for the transport acknowledgement.
    private func sendMessageNow(content: String, recipient: String) async {
        guard let recipientId = Int64(recipient.trimmingCharacters(in: .whitespacesAndNewlines)),
              !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            statusMessage = "Invalid P2P recipient or message"
            return
        }

        do {
            if p2pAutoDiscoveryMode {
                guard let p2p = p2pChatService else {
                    statusMessage = "P2P auto-discovery service unavailable"
                    return
                }
                let lanPeer = p2pLanDiscoveredPeersByAccount[recipientId]
                let peersJson: String
                if let lanPeer {
                    peersJson = try encodeJsonArray([lanPeer])
                } else {
                    peersJson = try p2p.discoverPeersJson(discoveryScope: "demo-room-\(p2pLocalAppId)", accountId: recipientId)
                }
                guard let data = peersJson.data(using: .utf8),
                      let peers = try JSONSerialization.jsonObject(with: data) as? [[String: Any]],
                      let peer = peers.first,
                      let deviceId = peer["device_id"] as? Int64,
                      let endpointId = peer["endpoint_id"] as? String,
                      let endpointTicket = peer["endpoint_ticket"] as? String else {
                    statusMessage = "No P2P peer discovered for recipient \(recipientId). Start LAN Discovery on both devices and refresh updates first."
                    return
                }
                try await p2p.registerDiscoveryPeerJson(peerJson: try encodeJsonObject(peer))
                let ack = try await p2p.sendTextToPeer(accountId: recipientId, deviceId: deviceId, content: content, endpointTicket: endpointTicket)
                statusMessage = "P2P message sent via \(lanPeer == nil ? "local registry" : "LAN discovery"): trace=\(ack.traceId) backend=not used"
                return
            }
            guard let messagingClient = messagingClient else {
                statusMessage = "P2P messaging client unavailable"
                return
            }
            let peer = PeerId(peerType: .user, id: recipientId, accessHash: 0)
            let messageId = try await messagingClient.sendMessageToPeer(peer: peer, content: content)
            statusMessage = "P2P message sent: \(messageId)"
        } catch {
            statusMessage = "Failed to send P2P message: \(error.localizedDescription)"
        }
    }


    /// Appends an awaited inbox batch to the displayed messages.
    private func refreshP2pInboxNow() async {
        do {
            guard let p2p = p2pChatService else {
                statusMessage = "P2P auto-discovery service unavailable"
                return
            }
            let inboundJson = try await p2p.drainInboundTextMessagesJson()
            guard let data = inboundJson.data(using: .utf8),
                  let inbound = try JSONSerialization.jsonObject(with: data) as? [[String: Any]],
                  !inbound.isEmpty else {
                statusMessage = "P2P inbox empty: backend=not used"
                return
            }
            for item in inbound {
                let traceId = item["trace_id"] as? String ?? UUID().uuidString
                let senderAccountId = item["sender_account_id"] as? Int64 ?? 0
                let targetAccountId = item["target_account_id"] as? Int64 ?? p2pLocalAccountIdValue() ?? 0
                let createdAt = item["created_at"] as? Int64 ?? Int64(Date().timeIntervalSince1970 * 1000)
                let content = item["content"] as? String ?? ""
                messages.append(Message(
                    id: traceId,
                    content: content,
                    sender: String(senderAccountId),
                    recipient: String(targetAccountId),
                    timestamp: UInt64(max(createdAt, 0)),
                    messageType: "p2p-text",
                    metadata: ["transport": "p2p-auto-discovery"],
                    isEncrypted: false,
                    replyToId: nil,
                    attachments: nil,
                    expiresAt: nil,
                    isRead: false,
                    isDelivered: true
                ))
            }
            if messages.count > 10 {
                messages.removeFirst(messages.count - 10)
            }
            statusMessage = "P2P inbox refreshed: \(inbound.count) message(s), backend=not used"
        } catch {
            statusMessage = "P2P inbox refresh failed: \(error.localizedDescription)"
        }
    }

    /// Queues a LAN discovery start after any pending discovery operation.
    func startLanDiscovery() {
        enqueueLanDiscovery { await $0.startLanDiscoveryNow() }
    }

    /// Queues a stop without blocking the SwiftUI action.
    func stopLanDiscovery() {
        enqueueLanDiscovery { await $0.stopLanDiscoveryNow() }
    }

    /// Queues a peer and event refresh on the active discovery instance.
    func refreshLanDiscoveryUpdates() {
        enqueueLanDiscovery { await $0.refreshLanDiscoveryUpdatesNow() }
    }

    /// Preserves button order while each binding operation suspends.
    private func enqueueLanDiscovery(_ operation: @escaping @MainActor (SDKViewModel) async -> Void) {
        let previous = lanDiscoveryTask
        lanDiscoveryTask = Task { [weak self] in
            await previous?.value
            guard let self else { return }
            await operation(self)
        }
    }

    /// Starts discovery for the local identity currently configured in the example.
    private func startLanDiscoveryNow() async {
        let runtimeStatus = MpIOSRuntime.initialize()
        p2pRuntimeStatus = runtimeStatus.isReadyForLanDiscovery
            ? "iOS runtime ready for LAN discovery"
            : "iOS runtime warning: \(runtimeStatus.error ?? "unknown")"
        guard runtimeStatus.isReadyForLanDiscovery else {
            p2pLanDiscoveryStatus = p2pRuntimeStatus
            return
        }

        guard let appId = Int64(p2pAppId.trimmingCharacters(in: .whitespacesAndNewlines)) else {
            p2pLanDiscoveryStatus = "Invalid LAN discovery app ID"
            return
        }
        guard let localAccountId = p2pLocalAccountIdValue(),
              let localDeviceId = p2pLocalDeviceIdValue() else {
            p2pLanDiscoveryStatus = "Invalid local LAN discovery account or device ID"
            return
        }

        do {
            try? await p2pDiscoveryService?.stop()
            let service = P2pDiscoveryService(
                appId: appId,
                accountId: localAccountId,
                deviceId: localDeviceId,
                endpointId: "ios-demo"
            )
            p2pDiscoveryService = service
            try await service.start()
            p2pLocalAppId = appId
            p2pLanDiscoveryUpdates.removeAll()
            p2pLanDiscoveredPeersByAccount.removeAll()

            let local = try parseJsonObject(service.localAdvertisementJson())
            let endpointId = local["endpoint_id"] as? String ?? "ios-demo"
            p2pLanDiscoveryStatus = "LAN discovery running: appId=\(appId) account=\(localAccountId) device=\(localDeviceId) endpoint=\(endpointId)"
            await refreshLanDiscoveryUpdatesNow()
        } catch {
            try? await p2pDiscoveryService?.stop()
            p2pDiscoveryService = nil
            p2pLanDiscoveryStatus = "LAN discovery start failed: \(error.localizedDescription)"
        }
    }

    /// Stops the current instance before clearing the example's handle.
    private func stopLanDiscoveryNow() async {
        try? await p2pDiscoveryService?.stop()
        p2pDiscoveryService = nil
        p2pLanDiscoveryStatus = "LAN discovery stopped"
    }

    /// Displays an awaited snapshot from the active instance.
    private func refreshLanDiscoveryUpdatesNow() async {
        guard let service = p2pDiscoveryService else {
            p2pLanDiscoveryStatus = "Start LAN discovery first"
            return
        }

        do {
            let updates = try parseJsonArray(await service.drainUpdatesJson())
            for item in updates {
                guard let payloadJson = item["payload_json"] as? String else { continue }
                let payload = try parseJsonObject(payloadJson)
                let kind = item["kind"] as? String ?? "p2p.unknown"
                let appId = payload["app_id"] as? NSNumber
                let date = payload["date"] as? NSNumber
                p2pLanDiscoveryUpdates.append(
                    "\(kind) app=\(appId?.int64Value ?? 0) at=\(date?.int64Value ?? 0)"
                )
            }
            if p2pLanDiscoveryUpdates.count > 6 {
                p2pLanDiscoveryUpdates.removeFirst(p2pLanDiscoveryUpdates.count - 6)
            }

            let peers = try parseJsonArray(await service.discoveredPeersJson())
            p2pLanDiscoveredPeersByAccount.removeAll()
            p2pLanDiscoveryPeers = peers.map { peer in
                let appId = (peer["app_id"] as? NSNumber)?.int64Value ?? 0
                let accountId = (peer["account_id"] as? NSNumber)?.int64Value ?? 0
                let deviceId = (peer["device_id"] as? NSNumber)?.int64Value ?? 0
                let endpointId = peer["endpoint_id"] as? String ?? "-"
                p2pLanDiscoveredPeersByAccount[accountId] = peer
                return "app=\(appId) account=\(accountId) device=\(deviceId) endpoint=\(endpointId)"
            }

            if updates.isEmpty {
                p2pLanDiscoveryStatus = "LAN discovery updates: no new updates"
            } else {
                p2pLanDiscoveryStatus = "LAN discovery updates: \(updates.count) new"
            }
        } catch {
            p2pLanDiscoveryStatus = "LAN discovery refresh failed: \(error.localizedDescription)"
        }
    }

    private func encodeJsonObject(_ object: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: object)
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    private func encodeJsonArray(_ array: [[String: Any]]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: array)
        return String(data: data, encoding: .utf8) ?? "[]"
    }

    private func p2pLocalAccountIdValue() -> Int64? {
        Int64(p2pLocalAccountIdText.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private func p2pLocalDeviceIdValue() -> Int64? {
        Int64(p2pLocalDeviceIdText.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    func injectExplicitE2eePeerMapping() {
        guard let sdkClient else {
            statusMessage = "SDK client unavailable"
            return
        }

        guard let chatId = Int64(e2eeChatId),
              let primaryPeer = Int64(e2eePrimaryPeerUserId),
              let backupPeer = Int64(e2eeBackupPeerUserId) else {
            statusMessage = "Invalid E2EE mapping input"
            return
        }

        do {
            try sdkClient.e2eeSetChatPeerMapping(chatId: chatId, peerUserId: primaryPeer)
            try sdkClient.e2eeSetChatPeerCandidates(chatId: chatId, peerUserIds: [primaryPeer, backupPeer])
            let caps = try sdkClient.e2eeRuntimeCapabilities()
            let explicitCount = caps["peer_mapping_explicit_candidate_chat_count"] ?? "n/a"
            statusMessage = "Injected E2EE mapping chat=\(chatId), explicit_count=\(explicitCount)"
        } catch {
            statusMessage = "E2EE mapping injection failed: \(error.localizedDescription)"
        }
    }

    // MARK: - Animation Emoji Methods

    func loadBundledTgsAnimation(name: String = "20") {
        guard let url = demoResourceUrl(
            forResource: name,
            withExtension: "tgs",
            subdirectory: "animation_emoji"
        ) else {
            animationStatus = "Missing bundled \(name).tgs"
            return
        }

        do {
            let data = try Data(contentsOf: url)
            animationRenderedFrameCounter = 0
            animationRenderedFrames = 0
            animationStatus = "Loading \(name).tgs..."
            animationPlayerController.loadAsync(data: data, cacheKeyHint: "ios-demo-\(name).tgs") { [weak self] result in
                guard let self else { return }
                switch result {
                case let .success(metadata):
                    self.isAnimationVisible = true
                    self.animationPlayerController.setVisible(self.isAnimationVisible)
                    self.animationPlayerController.play()
                    self.animationStatus = "Playing \(metadata.format): \(metadata.frameCount) frames, \(metadata.width)x\(metadata.height)"
                    self.updateAnimationCacheStats()
                case let .failure(error):
                    self.animationStatus = "TGS load failed: \(error.localizedDescription)"
                }
            }
        } catch {
            animationStatus = "TGS load failed: \(error.localizedDescription)"
        }
    }

    func playAnimation() {
        animationPlayerController.play()
    }

    func pauseAnimation() {
        animationPlayerController.pause()
    }

    func stopAnimation() {
        animationPlayerController.stop()
    }

    func toggleAnimationVisible() {
        isAnimationVisible.toggle()
        animationPlayerController.setVisible(isAnimationVisible)
    }

    func updateAnimationCacheStats() {
        do {
            animationCacheStats = try animationPlayerController.cacheStatsJson()
        } catch {
            animationCacheStats = "Cache stats failed: \(error.localizedDescription)"
        }
    }

    func bundledWebmEmojiUrl() -> URL? {
        let url = demoResourceUrl(
            forResource: "WEBM_AgADLT8AAgiT0Uk",
            withExtension: "webm",
            subdirectory: "animation_emoji"
        )
        webmEmojiStatus = url == nil ? "Missing bundled WebM custom emoji" : "Bundled WebM custom emoji loaded"
        return url
    }

    func loadBundledWebmEmoji() async {
        guard !isLoadingWebmEmoji else {
            webmEmojiStatus = "WebM custom emoji is already loading"
            return
        }
        guard let url = demoResourceUrl(
            forResource: "WEBM_AgADLT8AAgiT0Uk",
            withExtension: "webm",
            subdirectory: "animation_emoji"
        ) else {
            webmEmojiStatus = "Missing bundled WebM custom emoji"
            return
        }

        isLoadingWebmEmoji = true
        defer { isLoadingWebmEmoji = false }
        do {
            let fileManager = try await ensureWebmDemoFileManager()
            let capabilities = try webmEmojiPlayerController.requireWebmVp9Decoder(fileManager)
            webmEmojiStatus = "FFmpeg media engine ready: \(capabilities.engine)"
            webmEmojiRenderedFrameCounter = 0
            webmEmojiRenderedFrames = 0
            lastWebmStatusFrameTime = .distantPast
            let fileId = try await fileManager.importLocalMediaFile(
                localPath: url.path,
                fileIdHint: "ios-demo-webm-custom-emoji"
            )
            webmEmojiPlayerController.setVisible(true)
            webmEmojiStatus = "Imported WebM custom emoji via SDK: \(fileId)"
            let sequence = try await webmEmojiPlayerController.loadFromFileManager(
                fileManager,
                fileId: fileId,
                maxFrames: 120,
                fallbackFrameIntervalMs: 33,
                autoplay: true
            )
            webmEmojiRenderedFrames = max(webmEmojiRenderedFrames, webmEmojiRenderedFrameCounter)
            webmEmojiStatus = "Playing WebM custom emoji via SDK: \(sequence.frames.count) frames"
        } catch {
            webmEmojiStatus = "WebM SDK frame playback failed: \(error.localizedDescription)"
        }
    }

    func playWebmEmoji() async {
        guard webmEmojiPlayerController.isFrameSequenceLoaded else {
            await loadBundledWebmEmoji()
            return
        }
        webmEmojiPlayerController.setVisible(true)
        webmEmojiPlayerController.play()
    }

    func pauseWebmEmoji() {
        webmEmojiPlayerController.pause()
    }

    func stopWebmEmoji() {
        webmEmojiPlayerController.stop()
    }

    private func ensureWebmDemoFileManager() async throws -> MpSdk.FileManager {
        if let fileManager {
            return fileManager
        }
        if let webmDemoFileManager {
            return webmDemoFileManager
        }
        let authManager = try AuthManager(apiEndpoint: "https://api.example.com")
        let fileClient = try FileClient(apiEndpoint: "https://api.example.com", authManager: authManager)
        let fallback = try await MpSdk.FileManager.create(fileClient: fileClient)
        if let current = fileManager ?? webmDemoFileManager {
            return current
        }
        webmDemoFileManager = fallback
        return fallback
    }

    // MARK: - Native Video Compression Demo

    static func nativeVideoCompressionDemoRequestJson(
        inputPath: String,
        outputPath: String,
        quality: String = "medium",
        keepOriginalResolution: Bool = false,
        resolutionPreset: String? = "720p"
    ) throws -> String {
        var options: [String: Any] = [
            "quality": quality,
            "is_min_bitrate_check_enabled": true,
            "disable_audio": false,
            "keep_original_resolution": keepOriginalResolution,
            "output_container": "mp4",
        ]
        if let resolutionPreset {
            options["resolution_preset"] = resolutionPreset
        }
        let value: [String: Any] = [
            "input": [
                "kind": "local_file",
                "local_path": inputPath,
            ],
            "output": [
                "kind": "local_file",
                "local_path": outputPath,
            ],
            "options": options,
        ]
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        return String(data: data, encoding: .utf8) ?? "{}"
    }

    func runNativeVideoCompressionDemo() {
        runNativeVideoMediaDemo(
            mode: "compression",
            outputPrefix: "mp-demo-compressed",
            quality: nativeVideoQuality,
            keepOriginalResolution: false,
            resolutionPreset: nativeVideoResolutionPreset
        )
    }

    func runNativeVideoTranscodeDemo() {
        runNativeVideoMediaDemo(
            mode: "transcode",
            outputPrefix: "mp-demo-transcoded",
            quality: nativeVideoQuality,
            keepOriginalResolution: false,
            resolutionPreset: nativeVideoResolutionPreset
        )
    }

    func runSdkFfmpegVideoCompressionDemo() async {
        await runSdkFfmpegVideoEditorDemo(
            mode: "compression",
            op: "scale",
            quality: nativeVideoQuality,
            resolutionPreset: nativeVideoResolutionPreset
        )
    }

    func runSdkFfmpegVideoTranscodeDemo() async {
        await runSdkFfmpegVideoEditorDemo(
            mode: "transcode",
            op: "transcode",
            quality: nativeVideoQuality,
            resolutionPreset: nativeVideoResolutionPreset
        )
    }

    func runNativeVideoExampleSmokeIfRequested() {
        guard ProcessInfo.processInfo.arguments.contains("--run-native-video-example-smoke") else {
            return
        }
        DispatchQueue.global(qos: .utility).async {
            let records = [
                self.runNativeVideoMediaDemoBlocking(
                    mode: "compression",
                    outputPrefix: "mp-demo-smoke-compressed",
                    quality: "medium",
                    keepOriginalResolution: false,
                    resolutionPreset: "720p"
                ),
                self.runNativeVideoMediaDemoBlocking(
                    mode: "transcode",
                    outputPrefix: "mp-demo-smoke-transcoded",
                    quality: "high",
                    keepOriginalResolution: false,
                    resolutionPreset: "720p"
                ),
            ]
            self.writeNativeVideoSmokeRecords(records)
            DispatchQueue.main.async {
                self.nativeVideoCompressionStatus = "Native video smoke finished: \(records.map(\.status).joined(separator: ","))"
            }
        }
    }

    private func runNativeVideoMediaDemo(
        mode: String,
        outputPrefix: String,
        quality: String,
        keepOriginalResolution: Bool,
        resolutionPreset: String
    ) {
        guard let inputUrl = demoResourceUrl(forResource: "demos_video", withExtension: "mov") else {
            nativeVideoCompressionStatus = "Missing bundled demos_video.mov"
            return
        }

        let outputUrl = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("\(outputPrefix)-\(UUID().uuidString).mp4")
        try? Foundation.FileManager.default.removeItem(at: outputUrl)

        do {
            let compressor = MpNativeVideoCompressor()
            let capabilities = compressor.probeCapabilitiesJson()
            let requestJson = try Self.nativeVideoCompressionDemoRequestJson(
                inputPath: inputUrl.path,
                outputPath: outputUrl.path,
                quality: quality,
                keepOriginalResolution: keepOriginalResolution,
                resolutionPreset: keepOriginalResolution ? nil : resolutionPreset
            )
            nativeVideoCompressionStatus = "Native \(mode) started: \(capabilities)"
            nativeVideoCompressionHandle = try compressor.startCompressionJson(
                requestJson: requestJson,
                onProgress: { [weak self] progressJson in
                    DispatchQueue.main.async {
                        self?.nativeVideoCompressionStatus = "Native \(mode) progress: \(progressJson)"
                    }
                },
                completion: { [weak self] resultJson in
                    DispatchQueue.main.async {
                        self?.nativeVideoCompressionHandle = nil
                        self?.updateNativeVideoPlayback(mode: mode, resultJson: resultJson)
                        self?.nativeVideoCompressionStatus = "Native \(mode) result: \(resultJson)"
                    }
                }
            )
        } catch {
            nativeVideoCompressionHandle = nil
            nativeVideoCompressionStatus = "Native \(mode) demo failed: \(error.localizedDescription)"
        }
    }

    private func runSdkFfmpegVideoEditorDemo(
        mode: String,
        op: String,
        quality: String,
        resolutionPreset: String
    ) async {
        do {
            let inputUrl = try prepareSdkFfmpegDemoInputUrl()
            let mediaFileManager = try await ensureWebmDemoFileManager()
            let probeJson = mediaFileManager.ffmpegProbeJson()
            let capabilities = try MpFfmpegVideoEditorRequestBuilder.Capabilities.fromProbeJson(probeJson)
            sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) planning source: \(inputUrl.lastPathComponent)\n\(probeJson)"
            let plan = try MpFfmpegVideoEditorRequestBuilder.localFilePlan(
                preferredOp: op,
                inputLocalPath: inputUrl.path,
                quality: quality,
                resolutionPreset: resolutionPreset,
                capabilities: capabilities
            )
            let requestJson = plan.requestJson
            let fallback = plan.fallbackReason.map { " (\($0))" } ?? ""
            sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) started: \(plan.op)/\(plan.container)\(fallback)"
            Task {
                do {
                    let progressListener = ProgressListenerImpl { current, total in
                        let percent = total > 0 ? Int((Double(current) / Double(total)) * 100.0) : 0
                        DispatchQueue.main.async {
                            self.sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) progress: \(min(percent, 100))%"
                        }
                    }
                    let task = try await mediaFileManager.enqueueMediaTaskJsonWithProgress(
                        requestJson: requestJson,
                        progressListener: progressListener
                    )
                    self.updateSdkFfmpegVideoPlayback(mode: mode, task: task)
                    if task.status == .completed, task.outputLocalPath != nil {
                        self.sdkFfmpegVideoStatus = "\(self.describeSdkFfmpegTask(mode: mode, task: task))\n\(self.sdkFfmpegPlaybackTitle)"
                    } else {
                        self.sdkFfmpegVideoStatus = self.describeSdkFfmpegTask(mode: mode, task: task)
                    }
                } catch {
                    self.sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) failed: \(String(reflecting: error))"
                }
            }
        } catch {
            sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) demo failed: \(String(reflecting: error))"
        }
    }

    private struct NativeVideoSmokeRecord: Codable {
        let mode: String
        let status: String
        let outputPath: String?
        let outputSize: UInt64?
        let videoCodec: String?
        let playable: Bool?
        let error: String?
    }

    private struct MediaSmokeRecord: Codable, Sendable {
        let mode: String
        let status: String
        let frameCount: Int?
        let renderedFrames: Int?
        let rendererBackend: String?
        let error: String?
    }

    private struct WebmDemoSmokeRecord: Codable {
        let mode: String
        let status: String
        let renderedFrames: Int
        let isFrameSequenceLoaded: Bool
        let error: String?
    }

    private struct SdkFfmpegVideoSmokeRecord: Codable {
        let mode: String
        let status: String
        let op: String?
        let container: String?
        let videoCodec: String?
        let fallbackReason: String?
        let outputPath: String?
        let outputSize: UInt64?
        let playable: Bool?
        let resultJson: String?
        let taskError: String?
        let thrownError: String?
        let probeJson: String?
        let requestJson: String?
        let progressEvents: Int?
        let lastProgress: String?
    }

    private func runNativeVideoMediaDemoBlocking(
        mode: String,
        outputPrefix: String,
        quality: String,
        keepOriginalResolution: Bool,
        resolutionPreset: String
    ) -> NativeVideoSmokeRecord {
        guard let inputUrl = demoResourceUrl(forResource: "demos_video", withExtension: "mov") else {
            return NativeVideoSmokeRecord(mode: mode, status: "failed", outputPath: nil, outputSize: nil, videoCodec: nil, playable: false, error: "missing_fixture")
        }

        let outputUrl = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("\(outputPrefix)-\(UUID().uuidString).mp4")
        try? Foundation.FileManager.default.removeItem(at: outputUrl)

        do {
            let compressor = MpNativeVideoCompressor()
            let requestJson = try Self.nativeVideoCompressionDemoRequestJson(
                inputPath: inputUrl.path,
                outputPath: outputUrl.path,
                quality: quality,
                keepOriginalResolution: keepOriginalResolution,
                resolutionPreset: keepOriginalResolution ? nil : resolutionPreset
            )
            let semaphore = DispatchSemaphore(value: 0)
            var resultJson = "{}"
            _ = try compressor.startCompressionJson(
                requestJson: requestJson,
                onProgress: { _ in },
                completion: { value in
                    resultJson = value
                    semaphore.signal()
                }
            )
            if semaphore.wait(timeout: .now() + 120) == .timedOut {
                return NativeVideoSmokeRecord(mode: mode, status: "failed", outputPath: outputUrl.path, outputSize: nil, videoCodec: nil, playable: false, error: "timeout")
            }
            let data = Data(resultJson.utf8)
            let value = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            let outputPath = value["output_path"] as? String
            let playable = outputPath
                .map { AVURLAsset(url: URL(fileURLWithPath: $0)).isPlayable }
                ?? false
            return NativeVideoSmokeRecord(
                mode: mode,
                status: value["status"] as? String ?? "unknown",
                outputPath: outputPath,
                outputSize: (value["output_size"] as? NSNumber)?.uint64Value,
                videoCodec: value["video_codec"] as? String,
                playable: playable,
                error: value["message"] as? String
            )
        } catch {
            return NativeVideoSmokeRecord(mode: mode, status: "failed", outputPath: outputUrl.path, outputSize: nil, videoCodec: nil, playable: false, error: error.localizedDescription)
        }
    }

    private func writeNativeVideoSmokeRecords(_ records: [NativeVideoSmokeRecord]) {
        let destination = Foundation.FileManager.default
            .urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("native-video-smoke-results.jsonl")
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let lines = records.compactMap { record -> String? in
            guard let data = try? encoder.encode(record) else {
                return nil
            }
            return String(data: data, encoding: .utf8)
        }
        try? lines.joined(separator: "\n").appending("\n").write(to: destination, atomically: true, encoding: .utf8)
    }

    func runSdkFfmpegVideoSmokeIfRequested() {
        guard ProcessInfo.processInfo.arguments.contains("--run-sdk-ffmpeg-video-smoke") else {
            return
        }
        Task(priority: .utility) {
            if fileManager == nil {
                await initializeSDK()
            }
            let records = [
                await self.runSdkFfmpegVideoSmoke(mode: "compression", op: "scale", quality: "medium", resolutionPreset: "720p"),
                await self.runSdkFfmpegVideoSmoke(mode: "transcode", op: "transcode", quality: "medium", resolutionPreset: "720p"),
            ]
            self.writeSdkFfmpegVideoSmokeRecords(records)
            self.sdkFfmpegVideoStatus = "SDK FFmpeg video smoke finished: \(records.map(\.status).joined(separator: ","))"
        }
    }

    private func runSdkFfmpegVideoSmoke(
        mode: String,
        op: String,
        quality: String,
        resolutionPreset: String
    ) async -> SdkFfmpegVideoSmokeRecord {
        let inputUrl: URL
        do {
            inputUrl = try prepareSdkFfmpegDemoInputUrl()
        } catch {
            return SdkFfmpegVideoSmokeRecord(
                mode: mode,
                status: "failed",
                op: op,
                container: nil,
                videoCodec: nil,
                fallbackReason: nil,
                outputPath: nil,
                outputSize: nil,
                playable: false,
                resultJson: nil,
                taskError: nil,
                thrownError: String(reflecting: error),
                probeJson: nil,
                requestJson: nil,
                progressEvents: nil,
                lastProgress: nil
            )
        }

        do {
            let mediaFileManager = try await ensureWebmDemoFileManager()
            let probeJson = mediaFileManager.ffmpegProbeJson()
            let capabilities = try MpFfmpegVideoEditorRequestBuilder.Capabilities.fromProbeJson(probeJson)
            let plan = try MpFfmpegVideoEditorRequestBuilder.localFilePlan(
                preferredOp: op,
                inputLocalPath: inputUrl.path,
                quality: quality,
                resolutionPreset: resolutionPreset,
                capabilities: capabilities
            )
            var progressSnapshots: [(UInt64, UInt64)] = []
            let progressListener = ProgressListenerImpl { current, total in
                progressSnapshots.append((current, total))
            }
            let task = try await mediaFileManager.enqueueMediaTaskJsonWithProgress(
                requestJson: plan.requestJson,
                progressListener: progressListener
            )
            let outputPath = task.outputLocalPath
            let outputSize = outputPath.flatMap { path -> UInt64? in
                guard let attributes = try? Foundation.FileManager.default.attributesOfItem(atPath: path),
                      let size = attributes[.size] as? NSNumber else {
                    return nil
                }
                return size.uint64Value
            }
            let playable = outputPath.map { AVURLAsset(url: URL(fileURLWithPath: $0)).isPlayable }
            return SdkFfmpegVideoSmokeRecord(
                mode: mode,
                status: describeSdkFfmpegStatus(task.status),
                op: plan.op,
                container: plan.container,
                videoCodec: plan.videoCodec,
                fallbackReason: plan.fallbackReason,
                outputPath: outputPath,
                outputSize: outputSize,
                playable: playable,
                resultJson: task.resultJson,
                taskError: task.error,
                thrownError: nil,
                probeJson: probeJson,
                requestJson: plan.requestJson,
                progressEvents: progressSnapshots.count,
                lastProgress: progressSnapshots.last.map { "\($0.0)/\($0.1)" }
            )
        } catch {
            return SdkFfmpegVideoSmokeRecord(
                mode: mode,
                status: "thrown",
                op: op,
                container: nil,
                videoCodec: nil,
                fallbackReason: nil,
                outputPath: nil,
                outputSize: nil,
                playable: false,
                resultJson: nil,
                taskError: nil,
                thrownError: String(reflecting: error),
                probeJson: nil,
                requestJson: nil,
                progressEvents: nil,
                lastProgress: nil
            )
        }
    }

    private func describeSdkFfmpegStatus(_ status: MediaTaskStatus) -> String {
        switch status {
        case .pending:
            return "pending"
        case .running:
            return "running"
        case .cancelled:
            return "cancelled"
        case .completed:
            return "completed"
        case .failed:
            return "failed"
        }
    }

    private func writeSdkFfmpegVideoSmokeRecords(_ records: [SdkFfmpegVideoSmokeRecord]) {
        let destination = Foundation.FileManager.default
            .urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("sdk-ffmpeg-video-smoke-results.jsonl")
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let lines = records.compactMap { record -> String? in
            guard let data = try? encoder.encode(record) else {
                return nil
            }
            return String(data: data, encoding: .utf8)
        }
        try? lines.joined(separator: "\n").appending("\n").write(to: destination, atomically: true, encoding: .utf8)
    }

    func runExampleMediaSmokeIfRequested() {
        guard ProcessInfo.processInfo.arguments.contains("--run-example-media-smoke") else {
            return
        }
        let tgsUrl = demoResourceUrl(forResource: "20", withExtension: "tgs", subdirectory: "animation_emoji")
        Task(priority: .utility) {
            if fileManager == nil {
                await initializeSDK()
            }
            let tgs = await Task.detached(priority: .utility) {
                Self.runTgsSmokeBlocking(url: tgsUrl)
            }.value
            let webm = await runWebmSmoke()
            writeMediaSmokeRecords([tgs, webm])
            animationStatus = "Example media smoke finished"
            webmEmojiStatus = "Example media smoke finished"
        }
    }

    func runWebmDemoSmokeIfRequested() {
        guard ProcessInfo.processInfo.arguments.contains("--run-webm-demo-smoke") else {
            return
        }
        Task {
            await loadBundledWebmEmoji()
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            self.writeWebmDemoSmokeRecord(
                WebmDemoSmokeRecord(
                    mode: "webm-demo-ui-path",
                    status: self.webmEmojiStatus,
                    renderedFrames: self.webmEmojiRenderedFrames,
                    isFrameSequenceLoaded: self.webmEmojiPlayerController.isFrameSequenceLoaded,
                    error: self.webmEmojiRenderedFrames > 0 && self.webmEmojiPlayerController.isFrameSequenceLoaded ? nil : "webm_demo_did_not_render"
                )
            )
        }
    }

    private nonisolated static func runTgsSmokeBlocking(url: URL?) -> MediaSmokeRecord {
        guard let url else {
            return MediaSmokeRecord(mode: "tgs", status: "failed", frameCount: nil, renderedFrames: nil, rendererBackend: nil, error: "missing_fixture")
        }
        do {
            let controller = MpAnimationPlayerController()
            let rendererBackend = try controller.rendererBackend()
            guard rendererBackend == "rlottie" else {
                controller.release()
                return MediaSmokeRecord(
                    mode: "tgs",
                    status: "failed",
                    frameCount: nil,
                    renderedFrames: nil,
                    rendererBackend: rendererBackend,
                    error: "real_tgs_renderer_unavailable"
                )
            }
            var renderedFrames = 0
            controller.onFrame = { _, _ in renderedFrames += 1 }
            let metadata = try controller.load(data: try Data(contentsOf: url), cacheKeyHint: "ios-smoke-20.tgs")
            controller.release()
            return MediaSmokeRecord(mode: "tgs", status: "completed", frameCount: metadata.frameCount, renderedFrames: renderedFrames, rendererBackend: rendererBackend, error: nil)
        } catch {
            return MediaSmokeRecord(mode: "tgs", status: "failed", frameCount: nil, renderedFrames: nil, rendererBackend: nil, error: error.localizedDescription)
        }
    }

    private func runWebmSmoke() async -> MediaSmokeRecord {
        guard let url = demoResourceUrl(forResource: "WEBM_AgADLT8AAgiT0Uk", withExtension: "webm", subdirectory: "animation_emoji") else {
            return MediaSmokeRecord(mode: "webm", status: "failed", frameCount: nil, renderedFrames: nil, rendererBackend: nil, error: "missing_fixture")
        }
        do {
            let mediaFileManager = try await ensureWebmDemoFileManager()
            let controller = MpWebmEmojiPlayerController()
            defer { controller.release() }
            var renderedFrames = 0
            controller.onFrame = { _, _ in renderedFrames += 1 }
            let fileId = try await mediaFileManager.importLocalMediaFile(localPath: url.path, fileIdHint: "ios-smoke-webm-custom-emoji")
            let sequence = try await controller.loadFromFileManager(mediaFileManager, fileId: fileId, maxFrames: 8, fallbackFrameIntervalMs: 33, autoplay: false)
            controller.setVisible(true)
            controller.play()
            try await Task.sleep(nanoseconds: 350_000_000)
            return MediaSmokeRecord(mode: "webm", status: "completed", frameCount: sequence.frames.count, renderedFrames: renderedFrames, rendererBackend: nil, error: nil)
        } catch {
            return MediaSmokeRecord(mode: "webm", status: "failed", frameCount: nil, renderedFrames: 0, rendererBackend: nil, error: error.localizedDescription)
        }
    }

    private func writeMediaSmokeRecords(_ records: [MediaSmokeRecord]) {
        let destination = Foundation.FileManager.default
            .urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("example-media-smoke-results.jsonl")
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let lines = records.compactMap { record -> String? in
            guard let data = try? encoder.encode(record) else { return nil }
            return String(data: data, encoding: .utf8)
        }
        try? lines.joined(separator: "\n").appending("\n").write(to: destination, atomically: true, encoding: .utf8)
    }

    private func writeWebmDemoSmokeRecord(_ record: WebmDemoSmokeRecord) {
        let destination = Foundation.FileManager.default
            .urls(for: .documentDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("webm-demo-smoke-results.json")
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(record) else { return }
        try? data.write(to: destination, options: [.atomic])
    }

    private func updateNativeVideoPlayback(mode: String, resultJson: String) {
        guard let data = resultJson.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              object["status"] as? String == "completed",
              let outputPath = object["output_path"] as? String else {
            return
        }

        let url = URL(fileURLWithPath: outputPath)
        guard Foundation.FileManager.default.fileExists(atPath: url.path) else {
            nativeVideoCompressionStatus = "Native \(mode) completed but output is missing: \(outputPath)"
            return
        }
        nativeVideoPlaybackUrl = url
        nativeVideoPlaybackTitle = "Playable \(mode) output: \(url.lastPathComponent)"
    }

    private func updateSdkFfmpegVideoPlayback(mode: String, task: MediaTask) {
        guard task.status == .completed,
              let outputPath = task.outputLocalPath else {
            return
        }

        let url = URL(fileURLWithPath: outputPath)
        guard Foundation.FileManager.default.fileExists(atPath: url.path) else {
            sdkFfmpegVideoStatus = "SDK FFmpeg \(mode) completed but output is missing: \(outputPath)"
            return
        }
        sdkFfmpegPlaybackUrl = url
        sdkFfmpegPlaybackTitle = "Playable SDK FFmpeg \(mode) output: \(url.lastPathComponent)"
    }

    private func prepareSdkFfmpegDemoInputUrl() throws -> URL {
        guard let bundledUrl = demoResourceUrl(forResource: "demos_video", withExtension: "mov") else {
            throw NSError(domain: "MpSdkiOSApp.SDKFFmpeg", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Missing bundled demos_video.mov",
            ])
        }
        let destination = Foundation.FileManager.default.temporaryDirectory
            .appendingPathComponent("mp-sdk-ffmpeg-demo-input.mov")
        try? Foundation.FileManager.default.removeItem(at: destination)
        try Foundation.FileManager.default.copyItem(at: bundledUrl, to: destination)
        let attributes = try Foundation.FileManager.default.attributesOfItem(atPath: destination.path)
        let size = (attributes[.size] as? NSNumber)?.uint64Value ?? 0
        guard size > 0 else {
            throw NSError(domain: "MpSdkiOSApp.SDKFFmpeg", code: 2, userInfo: [
                NSLocalizedDescriptionKey: "Copied SDK FFmpeg demo input is empty: \(destination.path)",
            ])
        }
        return destination
    }

    private func describeSdkFfmpegTask(mode: String, task: MediaTask) -> String {
        let status: String
        switch task.status {
        case .pending:
            status = "pending"
        case .running:
            status = "running"
        case .cancelled:
            status = "cancelled"
        case .completed:
            status = "completed"
        case .failed:
            status = "failed"
        }
        let result = task.resultJson ?? task.error ?? "-"
        return "SDK FFmpeg \(mode) \(status): \(result)"
    }

    func cancelNativeVideoCompressionDemo() {
        nativeVideoCompressionHandle?.cancel()
        nativeVideoCompressionStatus = "Native video compression cancel requested"
    }
    
    private func updateConnectionState(_ state: ConnectionState) {
        switch state {
        case .connected:
            isConnected = true
            connectionStateText = "Connected"
        case .disconnected:
            isConnected = false
            connectionStateText = "Disconnected"
        case .connecting:
            isConnected = false
            connectionStateText = "Connecting..."
        case .reconnecting:
            isConnected = false
            connectionStateText = "Reconnecting..."
        case .error:
            isConnected = false
            connectionStateText = "Error"
        }
    }
    
    deinit {
        nativeVideoCompressionHandle?.cancel()
        let chatTask = p2pChatTask
        let chat = p2pChatService
        let discoveryTask = lanDiscoveryTask
        let discovery = p2pDiscoveryService
        let update = appLifecycleUpdate
        let client = sdkClient
        Task {
            await chatTask?.value
            try? await chat?.stop()
            await discoveryTask?.value
            try? await discovery?.stop()
            await update?.value
            try? await client?.shutdown()
        }
    }

    private func parseJsonObject(_ json: String) throws -> [String: Any] {
        guard let data = json.data(using: .utf8),
              let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw NSError(domain: "MpSdkExample", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Expected JSON object",
            ])
        }
        return object
    }

    private func parseJsonArray(_ json: String) throws -> [[String: Any]] {
        guard let data = json.data(using: .utf8),
              let array = try JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
            throw NSError(domain: "MpSdkExample", code: 2, userInfo: [
                NSLocalizedDescriptionKey: "Expected JSON array",
            ])
        }
        return array
    }

    private func demoResourceUrl(
        forResource name: String,
        withExtension ext: String,
        subdirectory: String? = nil
    ) -> URL? {
        #if SWIFT_PACKAGE
        let bundles: [Bundle] = [Bundle.module, Bundle.main]
        #else
        let bundles: [Bundle] = [Bundle.main]
        #endif

        for bundle in bundles {
            if let url = bundle.url(forResource: name, withExtension: ext, subdirectory: subdirectory) {
                return url
            }
            if let url = bundle.url(forResource: name, withExtension: ext) {
                return url
            }
        }

        return nil
    }
}

// MARK: - Listener Implementations

private class ProgressListenerImpl: ProgressListener {
    private let callback: (UInt64, UInt64) -> Void
    
    init(callback: @escaping (UInt64, UInt64) -> Void) {
        self.callback = callback
    }
    
    func onProgress(current: UInt64, total: UInt64) {
        callback(current, total)
    }

    func onProgressWithSpeed(current: UInt64, total: UInt64, speedBytesPerSec: Double) {
        callback(current, total)
    }

    func onStageChanged(stageName: String, stageDescription: String) {}

    func onError(errorMessage: String) {}

    func onCompleted() {}

    func onCancelled() {}
}

private enum FileResourceDemoError: LocalizedError {
    case sdkNotInitialized
    case invalidJson
    case missingJsonField(String)

    var errorDescription: String? {
        switch self {
        case .sdkNotInitialized:
            return "SDK file manager is not initialized"
        case .invalidJson:
            return "SDK returned invalid JSON"
        case let .missingJsonField(field):
            return "SDK JSON result is missing \(field)"
        }
    }
}

private class MessageListenerImpl: MessageListener {
    private let callback: (Message) -> Void
    
    init(callback: @escaping (Message) -> Void) {
        self.callback = callback
    }
    
    func onMessage(message: Message) {
        callback(message)
    }

    func onMessageDeleted(messageId: String) {}

    func onMessageDeliveryReceipt(messageId: String, deliveredAt: UInt64) {}

    func onMessageReadReceipt(messageId: String, userId: String, readAt: UInt64) {}

    func onMessageUpdated(message: Message) {}

    func onTypingIndicator(userId: String, isTyping: Bool) {}
}

private class ConnectionStateListenerImpl: ConnectionStateListener {
    private let callback: (ConnectionState) -> Void
    
    init(callback: @escaping (ConnectionState) -> Void) {
        self.callback = callback
    }
    
    func onStateChange(state: ConnectionState) {
        callback(state)
    }

    func onConnectionError(errorMessage: String) {}

    func onReconnectAttempt(attemptNumber: UInt32, maxAttempts: UInt32) {}

    func onNetworkQualityChanged(qualityScore: Double) {}
}
