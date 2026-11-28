import SwiftUI
import MpSdk
import AVKit

struct ContentView: View {
    @StateObject private var viewModel = SDKViewModel()
    @Environment(\.scenePhase) private var scenePhase
    
    var body: some View {
        NavigationView {
            ScrollView {
                VStack(spacing: 20) {
                    // SDK Status Section
                    StatusSection(viewModel: viewModel)
                    
                    // Authentication Section
                    AuthenticationSection(viewModel: viewModel)
                    
                    // File Operations Section
                    FileOperationsSection(viewModel: viewModel)

                    // Animation Emoji Section
                    AnimationEmojiSection(viewModel: viewModel)

                    // Native Media Section
                    NativeMediaSection(viewModel: viewModel)
                    
                    // Messaging Section
                    MessagingSection(viewModel: viewModel)
                    
                    Spacer()
                }
                .padding()
            }
            .navigationTitle("Owl SDK Demo")
            .task {
                await viewModel.initializeSDK()
                viewModel.runNativeVideoExampleSmokeIfRequested()
                viewModel.runSdkFfmpegVideoSmokeIfRequested()
                viewModel.runExampleMediaSmokeIfRequested()
                viewModel.runWebmDemoSmokeIfRequested()
            }
            .onChange(of: scenePhase) { newPhase in
                switch newPhase {
                case .background:
                    viewModel.handleAppBackground()
                case .active:
                    viewModel.handleAppForeground()
                default:
                    break
                }
            }
        }
    }
}

struct StatusSection: View {
    @ObservedObject var viewModel: SDKViewModel
    
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("SDK Status")
                .font(.headline)
            
            HStack {
                Circle()
                    .fill(viewModel.isSDKReady ? Color.green : Color.red)
                    .frame(width: 12, height: 12)
                Text(viewModel.isSDKReady ? "Ready" : "Not Ready")
                    .foregroundColor(viewModel.isSDKReady ? .green : .red)
                Spacer()
            }
            
            Text("Version: \(sdkVersion())")
                .font(.caption)
                .foregroundColor(.secondary)
            
            Text("Git SHA: \(sdkGitSha())")
                .font(.caption)
                .foregroundColor(.secondary)
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct AuthenticationSection: View {
    @ObservedObject var viewModel: SDKViewModel
    @State private var username = "testuser"
    @State private var password = "testpass"
    
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Authentication")
                .font(.headline)
            
            HStack {
                Circle()
                    .fill(viewModel.isAuthenticated ? Color.green : Color.red)
                    .frame(width: 12, height: 12)
                Text(viewModel.isAuthenticated ? "Authenticated" : "Not Authenticated")
                    .foregroundColor(viewModel.isAuthenticated ? .green : .red)
                Spacer()
            }
            
            if let token = viewModel.currentToken {
                Text("Token: \(token)")
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            
            if !viewModel.isAuthenticated {
                VStack(spacing: 8) {
                    TextField("Username", text: $username)
                        .textFieldStyle(RoundedBorderTextFieldStyle())
                    
                    SecureField("Password", text: $password)
                        .textFieldStyle(RoundedBorderTextFieldStyle())
                    
                    Button("Login") {
                        Task { await viewModel.login(username: username, password: password) }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(username.isEmpty || password.isEmpty || viewModel.isAuthInProgress)
                }
            } else {
                HStack {
                    Button("Refresh Token") {
                        Task { await viewModel.refreshToken() }
                    }
                    .buttonStyle(.bordered)
                    
                    Button("Logout") {
                        Task { await viewModel.logout() }
                    }
                    .buttonStyle(.bordered)
                }
                .disabled(viewModel.isAuthInProgress)
            }
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct FileOperationsSection: View {
    @ObservedObject var viewModel: SDKViewModel
    @State private var selectedFile: String = "sample.txt"
    
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("File Operations")
                .font(.headline)
            
            VStack(spacing: 8) {
                TextField("Filename", text: $selectedFile)
                    .textFieldStyle(RoundedBorderTextFieldStyle())
                
                HStack {
                    Button("Prepare Cache") {
                        Task { await viewModel.prepareLocalCacheDemo() }
                    }
                    .buttonStyle(.borderedProminent)
                    
                    Button("Prepare + Upload") {
                        Task { await viewModel.prepareAndUploadFileDemo() }
                    }
                    .buttonStyle(.bordered)
                }

                HStack {
                    Button("Get Path") {
                        Task { await viewModel.resolveUsablePathDemo() }
                    }
                    .buttonStyle(.bordered)

                    Button("Video + Cover") {
                        Task { await viewModel.prepareAndUploadVideoDemo() }
                    }
                    .buttonStyle(.bordered)
                }

                HStack {
                    Button("Get Media") {
                        Task { await viewModel.resolveMediaDemo() }
                    }
                    .buttonStyle(.bordered)

                    Button("Legacy Upload") {
                        Task { await viewModel.uploadFile(filename: selectedFile) }
                    }
                    .buttonStyle(.bordered)
                }

                Text(viewModel.fileResourceStatus)
                    .font(.caption)
                    .foregroundColor(.secondary)

                Text(viewModel.fileResourceSummary)
                    .font(.caption2)
                    .foregroundColor(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(Color(.secondarySystemBackground))
                    .cornerRadius(8)
                
                HStack {
                    Button("Clear Cache") {
                        Task { await viewModel.clearCache() }
                    }
                    .buttonStyle(.bordered)
                    
                    Text("Cache: \(viewModel.cacheSize) bytes")
                        .font(.caption)
                        .foregroundColor(.secondary)
                    
                    Spacer()
                }
            }
            
            if viewModel.uploadProgress > 0 {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Upload Progress")
                        .font(.caption)
                        .foregroundColor(.secondary)
                    
                    ProgressView(value: viewModel.uploadProgress)
                        .progressViewStyle(LinearProgressViewStyle())
                    
                    Text("\(Int(viewModel.uploadProgress * 100))%")
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
            }
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct MessagingSection: View {
    @ObservedObject var viewModel: SDKViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("P2P Chat Server")
                .font(.headline)

            VStack(spacing: 8) {
                TextField("Optional backend/ws override; blank = auto discovery", text: $viewModel.p2pServerUrl)
                    .textFieldStyle(RoundedBorderTextFieldStyle())
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()

                TextField("App ID", text: $viewModel.p2pAppId)
                    .textFieldStyle(RoundedBorderTextFieldStyle())
                    .keyboardType(.numbersAndPunctuation)

                HStack {
                    TextField("Local Account ID", text: $viewModel.p2pLocalAccountIdText)
                        .textFieldStyle(RoundedBorderTextFieldStyle())
                        .keyboardType(.numbersAndPunctuation)

                    TextField("Device ID", text: $viewModel.p2pLocalDeviceIdText)
                        .textFieldStyle(RoundedBorderTextFieldStyle())
                        .keyboardType(.numbersAndPunctuation)
                }

                Button("Start Auto Discovery") {
                    Task { await viewModel.rebuildP2pMessagingClient() }
                }
                .buttonStyle(.bordered)
            }

            HStack {
                Circle()
                    .fill(viewModel.isConnected ? Color.green : Color.red)
                    .frame(width: 12, height: 12)
                Text(viewModel.connectionStateText)
                    .foregroundColor(viewModel.isConnected ? .green : .red)
                Spacer()

                Button(viewModel.isConnected ? "Disconnect" : "Connect") {
                    if viewModel.isConnected {
                        viewModel.disconnect()
                    } else {
                        Task { await viewModel.connect() }
                    }
                }
                .buttonStyle(.bordered)
            }

            VStack(spacing: 8) {
                TextField("Recipient User ID", text: $viewModel.p2pRecipientUserId)
                    .textFieldStyle(RoundedBorderTextFieldStyle())
                    .keyboardType(.numbersAndPunctuation)

                HStack {
                    TextField("Message", text: $viewModel.p2pMessageText)
                        .textFieldStyle(RoundedBorderTextFieldStyle())

                    Button("Send") {
                        viewModel.sendMessage(
                            content: viewModel.p2pMessageText,
                            recipient: viewModel.p2pRecipientUserId
                        )
                        viewModel.p2pMessageText = ""
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(viewModel.p2pMessageText.isEmpty || viewModel.p2pRecipientUserId.isEmpty)
                }

                Button("Refresh Inbox") {
                    viewModel.refreshP2pInbox()
                }
                .buttonStyle(.bordered)
            }

            VStack(alignment: .leading, spacing: 8) {
                Text("LAN Discovery")
                    .font(.caption)
                    .foregroundColor(.secondary)

                Text(viewModel.p2pRuntimeStatus)
                    .font(.caption2)
                    .foregroundColor(.secondary)

                HStack {
                    Button("Start LAN Discovery") {
                        viewModel.startLanDiscovery()
                    }
                    .buttonStyle(.bordered)

                    Button("Stop") {
                        viewModel.stopLanDiscovery()
                    }
                    .buttonStyle(.bordered)
                }

                Button("Refresh Updates") {
                    viewModel.refreshLanDiscoveryUpdates()
                }
                .buttonStyle(.bordered)

                Text(viewModel.p2pLanDiscoveryStatus)
                    .font(.caption)
                    .foregroundColor(.secondary)

                if !viewModel.p2pLanDiscoveryPeers.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Discovered Peers")
                            .font(.caption)
                            .foregroundColor(.secondary)

                        ForEach(viewModel.p2pLanDiscoveryPeers, id: \.self) { peer in
                            Text(peer)
                                .font(.caption2)
                                .foregroundColor(.secondary)
                        }
                    }
                }

                if !viewModel.p2pLanDiscoveryUpdates.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Discovery Updates")
                            .font(.caption)
                            .foregroundColor(.secondary)

                        ForEach(viewModel.p2pLanDiscoveryUpdates, id: \.self) { update in
                            Text(update)
                                .font(.caption2)
                                .foregroundColor(.secondary)
                        }
                    }
                }
            }

            VStack(spacing: 8) {
                Text("E2EE Explicit Peer Mapping")
                    .font(.caption)
                    .foregroundColor(.secondary)

                TextField("Chat ID", text: $viewModel.e2eeChatId)
                    .textFieldStyle(RoundedBorderTextFieldStyle())

                TextField("Primary Peer User ID", text: $viewModel.e2eePrimaryPeerUserId)
                    .textFieldStyle(RoundedBorderTextFieldStyle())

                TextField("Backup Peer User ID", text: $viewModel.e2eeBackupPeerUserId)
                    .textFieldStyle(RoundedBorderTextFieldStyle())

                Button("Inject E2EE Mapping") {
                    viewModel.injectExplicitE2eePeerMapping()
                }
                .buttonStyle(.bordered)
            }

            if !viewModel.messages.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Recent Messages")
                        .font(.caption)
                        .foregroundColor(.secondary)

                    ForEach(viewModel.messages.suffix(6), id: \.id) { message in
                        VStack(alignment: .leading, spacing: 2) {
                            Text("\(message.sender) -> \(message.recipient)")
                                .font(.caption)
                                .fontWeight(.semibold)
                            Text(message.content)
                                .font(.caption)
                            Text("id=\(message.id) delivered=\(message.isDelivered) read=\(message.isRead)")
                                .font(.caption2)
                                .foregroundColor(.secondary)
                        }
                        .padding(.vertical, 2)
                    }
                }
            }
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct AnimationEmojiSection: View {
    @ObservedObject var viewModel: SDKViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Animation Emoji")
                .font(.headline)

            MpAnimationPlayerRepresentable(controller: viewModel.animationPlayerController)
                .frame(maxWidth: .infinity)
                .frame(height: 220)
                .fixedSize(horizontal: false, vertical: true)
                .clipped()
                .background(Color(.systemGray5))
                .cornerRadius(8)

            HStack {
                Button("Load TGS") {
                    viewModel.loadBundledTgsAnimation()
                }
                .buttonStyle(.borderedProminent)

                Button("Play") {
                    viewModel.playAnimation()
                }
                .buttonStyle(.bordered)

                Button("Pause") {
                    viewModel.pauseAnimation()
                }
                .buttonStyle(.bordered)

                Button("Stop") {
                    viewModel.stopAnimation()
                }
                .buttonStyle(.bordered)
            }

            HStack {
                Button("Toggle Visible") {
                    viewModel.toggleAnimationVisible()
                }
                .buttonStyle(.bordered)

                Button("Cache Stats") {
                    viewModel.updateAnimationCacheStats()
                }
                .buttonStyle(.bordered)
            }

            Text(viewModel.animationStatus)
                .font(.caption)
                .foregroundColor(.secondary)

            Text("Rendered TGS frames: \(viewModel.animationRenderedFrames)")
                .font(.caption)
                .foregroundColor(.secondary)

            Text("Cache: \(viewModel.animationCacheStats)")
                .font(.caption)
                .foregroundColor(.secondary)
                .lineLimit(3)

            VStack(alignment: .leading, spacing: 8) {
                Text("WebM Custom Emoji")
                    .font(.caption)
                    .foregroundColor(.secondary)

                MpWebmEmojiPlayerRepresentable(controller: viewModel.webmEmojiPlayerController)
                    .frame(maxWidth: .infinity)
                    .frame(height: 180)
                    .fixedSize(horizontal: false, vertical: true)
                    .clipped()
                    .background(Color(.systemGray5))
                    .cornerRadius(8)

                HStack {
                    Button("Load WebM via SDK") {
                        Task { await viewModel.loadBundledWebmEmoji() }
                    }
                    .buttonStyle(.borderedProminent)

                    Button("Play") {
                        Task { await viewModel.playWebmEmoji() }
                    }
                    .buttonStyle(.bordered)

                    Button("Pause") {
                        viewModel.pauseWebmEmoji()
                    }
                    .buttonStyle(.bordered)

                    Button("Stop") {
                        viewModel.stopWebmEmoji()
                    }
                    .buttonStyle(.bordered)
                }

                Text(viewModel.webmEmojiStatus)
                    .font(.caption)
                    .foregroundColor(.secondary)

                Text("Rendered WebM frames: \(viewModel.webmEmojiRenderedFrames)")
                    .font(.caption)
                    .foregroundColor(.secondary)
            }
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct NativeMediaSection: View {
    @ObservedObject var viewModel: SDKViewModel
    private let qualities = ["very_high", "high", "medium", "low", "very_low"]
    private let resolutionPresets = ["240p", "360p", "480p", "720p", "1080p"]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Native Media")
                .font(.headline)

            Text("Video Compression / MP4 Transcode")
                .font(.caption)
                .foregroundColor(.secondary)

            if let playbackUrl = viewModel.nativeVideoPlaybackUrl {
                VideoPlayer(player: AVPlayer(url: playbackUrl))
                    .frame(height: 220)
                    .background(Color.black)
                    .cornerRadius(8)

                Text(viewModel.nativeVideoPlaybackTitle)
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(2)
            }

            if let playbackUrl = viewModel.sdkFfmpegPlaybackUrl {
                VideoPlayer(player: AVPlayer(url: playbackUrl))
                    .frame(height: 220)
                    .background(Color.black)
                    .cornerRadius(8)

                Text(viewModel.sdkFfmpegPlaybackTitle)
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(2)
            }

            VStack(alignment: .leading, spacing: 8) {
                Picker("Quality", selection: $viewModel.nativeVideoQuality) {
                    ForEach(qualities, id: \.self) { quality in
                        Text(quality).tag(quality)
                    }
                }
                .pickerStyle(.segmented)

                Picker("Resolution", selection: $viewModel.nativeVideoResolutionPreset) {
                    ForEach(resolutionPresets, id: \.self) { preset in
                        Text(preset).tag(preset)
                    }
                }
                .pickerStyle(.segmented)

                Button("Run Native Video Compression") {
                    viewModel.runNativeVideoCompressionDemo()
                }
                .buttonStyle(.borderedProminent)

                Button("Run Native MP4 Transcode") {
                    viewModel.runNativeVideoTranscodeDemo()
                }
                .buttonStyle(.borderedProminent)

                Button("Run SDK FFmpeg Compression") {
                    Task { await viewModel.runSdkFfmpegVideoCompressionDemo() }
                }
                .buttonStyle(.borderedProminent)

                Button("Run SDK FFmpeg Transcode") {
                    Task { await viewModel.runSdkFfmpegVideoTranscodeDemo() }
                }
                .buttonStyle(.borderedProminent)

                Button("Cancel") {
                    viewModel.cancelNativeVideoCompressionDemo()
                }
                .buttonStyle(.bordered)
            }

            Text(viewModel.nativeVideoCompressionStatus)
                .font(.caption)
                .foregroundColor(.secondary)
                .lineLimit(6)

            Text(viewModel.sdkFfmpegVideoStatus)
                .font(.caption)
                .foregroundColor(.secondary)
                .lineLimit(6)
        }
        .padding()
        .background(Color(.systemGray6))
        .cornerRadius(10)
    }
}

struct MpAnimationPlayerRepresentable: UIViewRepresentable {
    let controller: MpAnimationPlayerController

    func makeUIView(context: Context) -> MpAnimationPlayerView {
        let view = MpAnimationPlayerView(playerController: controller)
        view.contentMode = .scaleAspectFit
        view.clipsToBounds = true
        view.backgroundColor = .systemGray5
        return view
    }

    func updateUIView(_ uiView: MpAnimationPlayerView, context: Context) {
        uiView.setPlayerVisible(uiView.window != nil && !uiView.isHidden && uiView.alpha > 0.01)
    }
}

struct MpWebmEmojiPlayerRepresentable: UIViewRepresentable {
    let controller: MpWebmEmojiPlayerController

    func makeUIView(context: Context) -> MpWebmEmojiPlayerView {
        let view = MpWebmEmojiPlayerView(playerController: controller)
        view.contentMode = .scaleAspectFit
        view.clipsToBounds = true
        view.backgroundColor = .systemGray5
        return view
    }

    func updateUIView(_ uiView: MpWebmEmojiPlayerView, context: Context) {
        uiView.setPlayerVisible(uiView.window != nil && !uiView.isHidden && uiView.alpha > 0.01)
    }
}

#Preview {
    ContentView()
}
