package co.mp.sdk.examples

import android.Manifest
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.SurfaceTexture
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.media.MediaMetadataRetriever
import android.media.MediaPlayer
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.text.InputType
import android.util.Log
import android.view.Surface
import android.view.TextureView
import android.view.View
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.TextView
import android.widget.ArrayAdapter
import androidx.appcompat.app.AppCompatActivity
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import co.mp.sdk.AuthManager
import co.mp.sdk.FileClient
import co.mp.sdk.FileTransferConnectionConfig
import co.mp.sdk.FileManager
import co.mp.sdk.FileTransportMode
import co.mp.sdk.ConnectionState
import co.mp.sdk.ConnectionStateListener
import co.mp.sdk.Message
import co.mp.sdk.MessageListener
import co.mp.sdk.MessagingClient
import co.mp.sdk.P2pChatService
import co.mp.sdk.P2pDiscoveryService
import co.mp.sdk.PeerId
import co.mp.sdk.PeerType
import co.mp.sdk.ProgressListener
import co.mp.sdk.SdkConfig
import co.mp.sdk.SdkClient
import co.mp.sdk.StorageBackendType
import co.mp.sdk.MpAndroidFileResourceFacade
import co.mp.sdk.MpAndroidRuntime
import co.mp.sdk.animation.MpAnimationPlayerView
import co.mp.sdk.animation.MpWebmEmojiPlayerView
import co.mp.sdk.createClient
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressionHandle
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.json.JSONArray
import java.io.File
import java.util.Locale
import java.util.UUID
import kotlin.math.absoluteValue

data class AndroidSdkFfmpegVideoEditorPlan(
    val requestJson: String,
    val op: String,
    val container: String,
    val videoCodec: String,
    val fallbackReason: String?,
)

/**
 * Minimal Android example aligned with generated UniFFI Kotlin API.
 */
class AndroidExampleActivity : AppCompatActivity() {
    companion object {
        private const val TAG = "AndroidExample"
        const val P2P_AUTO_DISCOVERY_ENDPOINT = "uak-p2p://auto-discovery"
        private const val REQUEST_P2P_LAN_PERMISSION = 4101

        private const val COLOR_SCREEN = 0xFFF8FAFC.toInt()
        private const val COLOR_SURFACE = 0xFFFFFFFF.toInt()
        private const val COLOR_SUBTLE_SURFACE = 0xFFF1F5F9.toInt()
        private const val COLOR_PRIMARY = 0xFF2563EB.toInt()
        private const val COLOR_TEXT = 0xFF111827.toInt()
        private const val COLOR_MUTED = 0xFF475569.toInt()
        private const val COLOR_BORDER = 0xFFE2E8F0.toInt()
        private const val COLOR_SUCCESS = 0xFF16A34A.toInt()
        private const val COLOR_WARNING = 0xFFF59E0B.toInt()


        @JvmStatic
        fun createP2pChatDemoConfig(
            storagePath: String?,
            appId: Long,
            serverUrl: String,
        ): SdkConfig =
            SdkConfig(
                appId = appId,
                invokeLayer = 0,
                apiEndpoint = resolveP2pDemoEndpoint(serverUrl),
                storagePath = storagePath,
                cacheSizeLimit = 67_108_864uL,
                chunkSize = 262_144u,
                enableAutoRetry = true,
                maxConcurrentUploads = 3u,
                maxConcurrentDownloads = 3u,
                messagingServerUrl = resolveP2pDemoEndpoint(serverUrl),
                maxMessageHistorySize = 1_000u,
                reconnectMaxAttempts = 10u,
                reconnectDelayMs = 2_000uL,
                deviceName = "Android P2P Demo",
                systemVersion = "Android",
                appVersion = "example",
                deviceId = null,
                refreshBeforeExpirySecs = 300L,
                connectTimeoutSecs = 10uL,
                requestTimeoutSecs = 15uL,
                fileOperationTimeoutSecs = 120uL,
                authTimeoutSecs = 20uL,
                messagingTimeoutSecs = 20uL,
                debugLogging = true,
                enableMetrics = false,
                enableCrashReporting = false,
                preferredStorageBackend = StorageBackendType.MEMORY,
                fileTransportMode = FileTransportMode.AUTO,
                fileTransferConnections = defaultFileTransferConnections(),
                storageEncryptionKeySize = 256uL,
                enableStorageCompression = false,
                maxRetryAttempts = 3u,
                retryDelayMs = 500uL,
                enableNetworkCaching = true,
                networkCacheSizeLimit = 16_777_216uL,
                verifySslCertificates = true,
                trustedCaCertificates = null,
                enableCertificatePinning = false,
                legacySecretChatEnabled = false,
                allowPlaceholderRpcTransport = true,
            )

        @JvmStatic
        fun defaultFileTransferConnections(): FileTransferConnectionConfig =
            FileTransferConnectionConfig(
                maxConnectionsPerDevice = 3u,
                idleTimeoutMs = 30_000uL,
                requestTimeoutMs = 120_000uL,
            )

        @JvmStatic
        fun resolveP2pDemoEndpoint(serverUrl: String): String =
            serverUrl.trim().ifEmpty { P2P_AUTO_DISCOVERY_ENDPOINT }

        fun isP2pAutoDiscoveryEndpoint(endpoint: String): Boolean =
            endpoint == P2P_AUTO_DISCOVERY_ENDPOINT

        @JvmStatic
        fun resolveP2pMessagingEndpoint(config: SdkConfig): String =
            config.messagingServerUrl ?: config.apiEndpoint

        @JvmStatic
        fun createP2pDemoEndpointId(
            modelName: String?,
            androidId: String?,
            installId: String?,
            appId: Long,
            localAccountId: Long,
            localDeviceId: Long,
        ): String {
            val model = modelName
                ?.lowercase(Locale.US)
                ?.replace(Regex("[^a-z0-9]+"), "-")
                ?.trim('-')
                ?.ifBlank { null }
                ?: "android"
            val idSuffix = androidId
                ?.lowercase(Locale.US)
                ?.replace(Regex("[^a-z0-9]"), "")
                ?.takeLast(6)
                ?.ifBlank { null }
                ?: installId
                    ?.lowercase(Locale.US)
                    ?.replace(Regex("[^a-z0-9]"), "")
                    ?.takeLast(6)
                    ?.ifBlank { null }
                ?: "unknown"
            val appPart = if (appId < 0) "app-${appId.absoluteValue}" else "app$appId"
            return "android-$model-$idSuffix-$appPart-a$localAccountId-d$localDeviceId"
        }

        @JvmStatic
        fun createDemoConfig(storagePath: String?): SdkConfig =
            SdkConfig(
                appId = 1L,
                invokeLayer = 0,
                apiEndpoint = "https://api.example.com",
                storagePath = storagePath,
                cacheSizeLimit = 67_108_864uL,
                chunkSize = 262_144u,
                enableAutoRetry = true,
                maxConcurrentUploads = 3u,
                maxConcurrentDownloads = 3u,
                messagingServerUrl = "wss://msg.example.com/ws",
                maxMessageHistorySize = 1_000u,
                reconnectMaxAttempts = 10u,
                reconnectDelayMs = 2_000uL,
                deviceName = "Android Example",
                systemVersion = "Android",
                appVersion = "example",
                deviceId = null,
                refreshBeforeExpirySecs = 300L,
                connectTimeoutSecs = 10uL,
                requestTimeoutSecs = 15uL,
                fileOperationTimeoutSecs = 120uL,
                authTimeoutSecs = 20uL,
                messagingTimeoutSecs = 20uL,
                debugLogging = true,
                enableMetrics = false,
                enableCrashReporting = false,
                preferredStorageBackend = StorageBackendType.MEMORY,
                fileTransportMode = FileTransportMode.AUTO,
                fileTransferConnections = defaultFileTransferConnections(),
                storageEncryptionKeySize = 256uL,
                enableStorageCompression = false,
                maxRetryAttempts = 3u,
                retryDelayMs = 500uL,
                enableNetworkCaching = true,
                networkCacheSizeLimit = 16_777_216uL,
                verifySslCertificates = true,
                trustedCaCertificates = null,
                enableCertificatePinning = false,
                legacySecretChatEnabled = false,
                allowPlaceholderRpcTransport = true,
            )

        @JvmStatic
        fun createNativeVideoCompressionDemoRequestJson(
            inputPath: String,
            outputPath: String,
            quality: String = "medium",
            keepOriginalResolution: Boolean = false,
            resolutionPreset: String? = "720p",
        ): String =
            JSONObject()
                .put(
                    "input",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", inputPath),
                )
                .put(
                    "output",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", outputPath),
                )
                .put(
                    "options",
                    JSONObject()
                        .put("quality", quality)
                        .put("is_min_bitrate_check_enabled", true)
                        .put("disable_audio", false)
                        .put("keep_original_resolution", keepOriginalResolution)
                        .put("resolution_preset", resolutionPreset)
                        .put("output_container", "mp4"),
                )
                .toString()

        @JvmStatic
        fun createSdkFfmpegVideoEditorRequestJson(
            op: String,
            inputFileId: String? = null,
            inputLocalPath: String? = null,
            quality: String = "medium",
            resolutionPreset: String = "720p",
            videoCodec: String = "h264",
            audioCodec: String = "copy",
            container: String = "mp4",
        ): String {
            val input = when {
                !inputLocalPath.isNullOrBlank() -> JSONObject()
                    .put("kind", "local_file")
                    .put("local_path", inputLocalPath)
                !inputFileId.isNullOrBlank() -> JSONObject()
                    .put("kind", "cached_file")
                    .put("file_id", inputFileId)
                else -> throw IllegalArgumentException("inputFileId or inputLocalPath is required")
            }
            return JSONObject()
                .put("op", op)
                .put("input", input)
                .put(
                    "options",
                    JSONObject()
                        .put("video_codec", videoCodec)
                        .put("audio_codec", audioCodec)
                        .put("container", container)
                        .put("quality", quality)
                        .put("resolution_preset", resolutionPreset)
                        .put("is_min_bitrate_check_enabled", true),
                )
                .toString()
        }

        @JvmStatic
        fun createSdkFfmpegVideoEditorPlan(
            preferredOp: String,
            inputFileId: String? = null,
            inputLocalPath: String? = null,
            quality: String = "medium",
            resolutionPreset: String = "720p",
            probeJson: String,
        ): AndroidSdkFfmpegVideoEditorPlan {
            val probe = JSONObject(probeJson)
            val hasH264 = probe.optBoolean("has_h264_encoder") ||
                probe.optBoolean("has_libx264_encoder") ||
                probe.optBoolean("has_h264_videotoolbox_encoder")
            if (hasH264) {
                return AndroidSdkFfmpegVideoEditorPlan(
                    requestJson = createSdkFfmpegVideoEditorRequestJson(
                        op = preferredOp,
                        inputFileId = inputFileId,
                        inputLocalPath = inputLocalPath,
                        quality = quality,
                        resolutionPreset = resolutionPreset,
                        audioCodec = "none",
                    ),
                    op = preferredOp,
                    container = "mp4",
                    videoCodec = "h264",
                    fallbackReason = null,
                )
            }

            if (probe.optBoolean("has_libvpx_vp9_encoder")) {
                return AndroidSdkFfmpegVideoEditorPlan(
                    requestJson = createSdkFfmpegVideoEditorRequestJson(
                        op = "export_webm",
                        inputFileId = inputFileId,
                        inputLocalPath = inputLocalPath,
                        quality = quality,
                        resolutionPreset = resolutionPreset,
                        videoCodec = "vp9",
                        audioCodec = "none",
                        container = "webm",
                    ),
                    op = "export_webm",
                    container = "webm",
                    videoCodec = "vp9",
                    fallbackReason = "H.264 encoder unavailable; falling back to libvpx-vp9 WebM export",
                )
            }

            throw IllegalStateException("linked FFmpeg has no available H.264 or libvpx-vp9 video encoder")
        }
    }

    private var sdkClient: SdkClient? = null
    private val sdkScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val sdkSetupMutex = Mutex()
    private var animationPreview: MpAnimationPlayerView? = null
    private var webmEmojiPreview: MpWebmEmojiPlayerView? = null
    private var generatedVideoPreviewContainer: FrameLayout? = null
    private var generatedVideoTextureView: TextureView? = null
    private var generatedVideoPosterView: ImageView? = null
    private var generatedVideoPlayer: MediaPlayer? = null
    private var generatedVideoSurface: Surface? = null
    private var pendingGeneratedVideoFile: File? = null
    private var pendingGeneratedVideoLabel: String? = null
    private var generatedVideoStatusSink: TextView? = null
    private var nativeVideoCompressionHandle: MpNativeVideoCompressionHandle? = null
    private var mediaDemoAuthManager: AuthManager? = null
    private var mediaDemoFileClient: FileClient? = null
    private var mediaDemoFileManager: FileManager? = null
    private var fileResourceFacade: MpAndroidFileResourceFacade? = null
    private val fileResourceFacadeMutex = Mutex()
    private var demoPreparedFileId: String? = null
    private var demoUploadedServerFileId: String? = null
    private var demoVideoServerFileId: String? = null
    private var p2pAuthManager: AuthManager? = null
    private var p2pMessagingClient: MessagingClient? = null
    private var p2pChatService: P2pChatService? = null
    private val p2pChatMutex = Mutex()
    private var p2pMessageListener: MessageListener? = null
    private var p2pConnectionStateListener: ConnectionStateListener? = null
    private var p2pDiscoveryService: P2pDiscoveryService? = null
    private val p2pDiscoveryMutex = Mutex()
    private var p2pMulticastLock: WifiManager.MulticastLock? = null
    private var p2pAutoDiscoveryMode = false
    private var p2pRuntimeReady = false
    private val p2pRecentMessages = ArrayDeque<String>()
    private val p2pDiscoveryUpdates = ArrayDeque<String>()
    private val p2pLanDiscoveredPeers = LinkedHashMap<String, JSONObject>()
    private val p2pConnectedPeerKeys = LinkedHashSet<String>()
    private var p2pInboxPollJob: Job? = null
    private var p2pLocalAppId = 0L
    private var p2pRecipientInput: EditText? = null
    private var p2pSelectedPeerKey: String? = null
    private var p2pSelectedPeerStatus: TextView? = null
    private var p2pPeerListContainer: LinearLayout? = null
    private val demoPreferences: SharedPreferences by lazy {
        getSharedPreferences("mp-sdk-example", Context.MODE_PRIVATE)
    }
    private var animationRenderedFrames = 0
    private var webmRenderedFrames = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val scrollView = ScrollView(this)
        val layout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(16), dp(16), dp(24))
            setBackgroundColor(COLOR_SCREEN)
        }
        scrollView.setBackgroundColor(COLOR_SCREEN)
        scrollView.clipToPadding = false
        scrollView.setPadding(0, 0, 0, dp(72))
        scrollView.addView(layout)

        val status = TextView(this).apply {
            text = "SDK example ready"
            textSize = 16f
            setTextColor(COLOR_TEXT)
            setTypeface(typeface, Typeface.BOLD)
        }

        val validateButton = primaryButton("Build Demo Config").apply {
            text = "Build Demo Config"
            setOnClickListener {
                val config = createDemoConfig(filesDir.absolutePath)
                status.text = "Config ready: ${config.apiEndpoint}, backend=${config.preferredStorageBackend}"
                Log.i(TAG, "Demo config built: $config")
            }
        }

        val injectE2eeMappingButton = secondaryButton("Inject E2EE Peer Mapping").apply {
            text = "Inject E2EE Peer Mapping"
            setOnClickListener {
                sdkScope.launch {
                    try {
                        val client = ensureClient()
                        val chatId = 8801L
                        val primaryPeer = 7001L
                        val backupPeer = 7002L

                        client.e2eeSetChatPeerMapping(chatId, primaryPeer)
                        client.e2eeSetChatPeerCandidates(chatId, listOf(primaryPeer, backupPeer))
                        val caps = client.e2eeRuntimeCapabilities()

                        status.text =
                            "E2EE mapping injected: chat=$chatId peers=[$primaryPeer,$backupPeer], explicit_count=${caps["peer_mapping_explicit_candidate_chat_count"]}"
                        Log.i(TAG, "Injected explicit E2EE peer mapping, capabilities=$caps")
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (t: Throwable) {
                        status.text = "E2EE mapping injection failed: ${t.message}"
                        Log.e(TAG, "Failed to inject explicit E2EE peer mapping", t)
                    }
                }
            }
        }

        val p2pSection = sectionContainer()
        val p2pTitle = sectionTitle("P2P LAN Chat")
        val p2pSubtitle = supportingText("Use Phone A on one device and Phone B on the other. Start Chat on both devices, then connect one discovered node from the list.")
        val p2pStatus = statusPanel("Select Phone A or Phone B, then tap Start Chat on both devices.", COLOR_PRIMARY)
        val p2pMessages = outputPanel("Recent messages: -")
        val p2pDiscoveryStatus = statusPanel("LAN status: waiting to start", COLOR_WARNING)
        val p2pDiscoveryPeers = peerListPanel()
        p2pPeerListContainer = p2pDiscoveryPeers
        renderP2pPeerList(p2pDiscoveryPeers, p2pDiscoveryStatus)
        val p2pServerUrl = demoInput(
            hint = "Optional backend/ws override",
            value = "",
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
        )
        val p2pAppId = demoInput("App ID", "1", InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED)
        val p2pLocalAccount = demoInput("Local account", suggestedP2pAccountId().toString(), InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED)
        val p2pLocalDevice = demoInput("Local device", suggestedP2pDeviceId().toString(), InputType.TYPE_CLASS_NUMBER)
        val p2pRecipient = demoInput("Recipient account", "7001", InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED)
        p2pRecipientInput = p2pRecipient
        applyP2pPresetForAccount(
            localAccount = p2pLocalAccount,
            localDevice = p2pLocalDevice,
            recipient = p2pRecipient,
            accountId = p2pLocalAccount.text.toString().toLongOrNull() ?: 7001L,
        )
        val p2pMessage = demoInput(
            hint = "Message",
            value = "Hello from Android P2P demo",
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES,
        )
        val p2pRoleStatus = statusPanel(
            currentP2pRoleText(p2pLocalAccount.text.toString(), p2pLocalDevice.text.toString(), p2pRecipient.text.toString()),
            COLOR_SUCCESS,
        )
        val p2pUsePhoneAButton = secondaryButton("Use Phone A").apply {
            setOnClickListener {
                applyP2pPresetForAccount(p2pLocalAccount, p2pLocalDevice, p2pRecipient, 7001L)
                p2pRoleStatus.text = currentP2pRoleText(
                    p2pLocalAccount.text.toString(),
                    p2pLocalDevice.text.toString(),
                    p2pRecipient.text.toString(),
                )
                p2pStatus.text = "Phone A selected. On the other phone choose Phone B, then tap Start P2P on both."
            }
        }
        val p2pUsePhoneBButton = secondaryButton("Use Phone B").apply {
            setOnClickListener {
                applyP2pPresetForAccount(p2pLocalAccount, p2pLocalDevice, p2pRecipient, 7002L)
                p2pRoleStatus.text = currentP2pRoleText(
                    p2pLocalAccount.text.toString(),
                    p2pLocalDevice.text.toString(),
                    p2pRecipient.text.toString(),
                )
                p2pStatus.text = "Phone B selected. On the other phone choose Phone A, then tap Start P2P on both."
            }
        }
        initializeAndroidRuntimeForP2p(p2pStatus)
        val p2pSelectedPeer = statusPanel("Selected node: none", COLOR_WARNING)
        p2pSelectedPeerStatus = p2pSelectedPeer
        val p2pStartButton = primaryButton("Start Chat").apply {
            setOnClickListener {
                p2pRoleStatus.text = currentP2pRoleText(
                    p2pLocalAccount.text.toString(),
                    p2pLocalDevice.text.toString(),
                    p2pRecipient.text.toString(),
                )
                queueP2pChatAction {
                    startP2pGuidedFlow(
                        serverUrl = p2pServerUrl.text.toString(),
                        appIdText = p2pAppId.text.toString(),
                        localAccountText = p2pLocalAccount.text.toString(),
                        localDeviceText = p2pLocalDevice.text.toString(),
                        status = p2pStatus,
                        messages = p2pMessages,
                        discoveryStatus = p2pDiscoveryStatus,
                        peerList = p2pDiscoveryPeers,
                    )
                }
            }
        }
        val p2pBuildButton = secondaryButton("Advanced: Start Transport").apply {
            setOnClickListener {
                queueP2pChatAction {
                    buildP2pChatClient(
                        serverUrl = p2pServerUrl.text.toString(),
                        appIdText = p2pAppId.text.toString(),
                        localAccountText = p2pLocalAccount.text.toString(),
                        localDeviceText = p2pLocalDevice.text.toString(),
                        status = p2pStatus,
                        messages = p2pMessages,
                    )
                }
            }
        }
        val p2pConnectButton = secondaryButton("Advanced: Connect").apply {
            setOnClickListener { queueP2pChatAction { connectP2pChat(p2pStatus) } }
        }
        val p2pDisconnectButton = secondaryButton("Stop Chat").apply {
            setOnClickListener { queueP2pChatAction { disconnectP2pChat(p2pStatus) } }
        }
        val p2pSendButton = primaryButton("Send").apply {
            setOnClickListener {
                val content = p2pMessage.text.toString()
                queueP2pChatAction { sendP2pChatMessage(content, p2pStatus, p2pMessages) }
            }
        }
        val p2pRefreshInboxButton = secondaryButton("Inbox").apply {
            setOnClickListener {
                queueP2pChatAction { refreshP2pAutoDiscoveryInbox(p2pStatus, p2pMessages) }
            }
        }
        val p2pStartLanDiscoveryButton = secondaryButton("Restart Discovery").apply {
            setOnClickListener {
                sdkScope.launch {
                    startLanDiscovery(
                        appIdText = p2pAppId.text.toString(),
                        localAccountText = p2pLocalAccount.text.toString(),
                        localDeviceText = p2pLocalDevice.text.toString(),
                        status = p2pDiscoveryStatus,
                        peerList = p2pDiscoveryPeers,
                    )
                }
            }
        }
        val p2pStopLanDiscoveryButton = secondaryButton("Stop LAN").apply {
            setOnClickListener { sdkScope.launch { stopLanDiscovery(p2pDiscoveryStatus) } }
        }
        val p2pRefreshLanDiscoveryButton = secondaryButton("Refresh LAN").apply {
            setOnClickListener {
                sdkScope.launch {
                    p2pDiscoveryMutex.withLock {
                        refreshLanDiscovery(p2pDiscoveryStatus, p2pDiscoveryPeers)
                    }
                }
            }
        }

        val animationSection = sectionContainer()
        val animationTitle = sectionTitle("Animation Emoji")

        val fileResourceSection = sectionContainer()
        val fileResourceTitle = sectionTitle("File Resource Flow")
        val fileResourceSubtitle = supportingText("Cache first, then upload, then resolve by fileId. Android URI handling stays in Kotlin; Rust SDK receives bytes/fileIds only.")
        val fileResourceStatus = outputPanel("Ready. Tap Prepare Cache to create a local SDK cache entry.")
        val fileResourcePrepareButton = primaryButton("Prepare Cache").apply {
            setOnClickListener {
                runFileResourcePrepareDemo(fileResourceStatus)
            }
        }
        val fileResourceUploadButton = primaryButton("Prepare + Upload").apply {
            setOnClickListener {
                runFileResourceUploadDemo(fileResourceStatus)
            }
        }
        val fileResourceResolveButton = secondaryButton("Get Path").apply {
            setOnClickListener {
                runFileResourceResolveDemo(fileResourceStatus)
            }
        }
        val fileResourceVideoButton = secondaryButton("Video + Cover").apply {
            setOnClickListener {
                runFileResourceVideoDemo(fileResourceStatus)
            }
        }
        val fileResourceMediaButton = secondaryButton("Get Media").apply {
            setOnClickListener {
                runFileResourceMediaDemo(fileResourceStatus)
            }
        }

        val animationStatus = outputPanel("TGS player not loaded")

        val animationPreview = MpAnimationPlayerView(this).apply {
            adjustViewBounds = false
            scaleType = ImageView.ScaleType.FIT_CENTER
            setBackgroundColor(0xFFE5E7EB.toInt())
            minimumHeight = dp(220)
            layoutParams = fixedPreviewLayoutParams(220)
            playerController.addFrameListener { _, frameIndex ->
                post {
                    animationRenderedFrames += 1
                    animationStatus.text = "TGS frame rendered: $frameIndex, total=$animationRenderedFrames"
                }
            }
            playerController.onStatusChanged = { message ->
                runOnUiThread {
                    animationStatus.text = message
                }
            }
        }
        this.animationPreview = animationPreview

        val loadTgsButton = Button(this).apply {
            text = "Load 20.tgs via Native Glue Player"
            setOnClickListener {
                animationRenderedFrames = 0
                animationPreview.stop()
                animationStatus.text = "Loading 20.tgs..."
                Thread {
                    try {
                        val bytes = assets.open("animation_emoji/20.tgs").use { it.readBytes() }
                        val metadata = animationPreview.playerController.load(bytes, "android-demo-20.tgs")
                        val runtimeInfo = JSONObject(animationPreview.playerController.runtimeInfoJson())
                        val rendererBackend = runtimeInfo.optString("renderer_backend", "unknown")
                        val degradedReason = runtimeInfo
                            .optString("degraded_reason")
                            .takeIf { it.isNotBlank() && it != "null" }
                        runOnUiThread {
                            animationPreview.setPlayerVisible(true)
                            animationPreview.play()
                            animationStatus.text =
                                "Playing ${metadata.format}: ${metadata.frameCount} frames, ${metadata.width}x${metadata.height}, renderer=$rendererBackend" +
                                    (degradedReason?.let { "\n$it" } ?: "")
                            Log.i(TAG, "Animation loaded metadata=$metadata runtime=$runtimeInfo")
                        }
                    } catch (t: Throwable) {
                        runOnUiThread {
                            animationStatus.text = "TGS load failed: ${t.message}"
                            Log.e(TAG, "Failed to load TGS animation", t)
                        }
                    }
                }
                    .apply { name = "mp-demo-load-tgs" }
                    .start()
            }
        }

        val playTgsButton = Button(this).apply {
            text = "Play"
            setOnClickListener {
                animationPreview.play()
            }
        }

        val pauseTgsButton = Button(this).apply {
            text = "Pause"
            setOnClickListener {
                animationPreview.pause()
            }
        }

        val stopTgsButton = Button(this).apply {
            text = "Stop"
            setOnClickListener {
                animationPreview.stop()
            }
        }

        val visibilityButton = Button(this).apply {
            text = "Toggle Visible"
            var visible = true
            setOnClickListener {
                visible = !visible
                animationPreview.setPlayerVisible(visible)
            }
        }

        val cacheStatsButton = Button(this).apply {
            text = "Cache Stats"
            setOnClickListener {
                animationStatus.text = animationPreview.playerController.cacheStatsJson()
            }
        }

        val webmTitle = subsectionTitle("WebM Custom Emoji")

        val webmStatus = outputPanel("WebM custom emoji not started")

        val nativeVideoStatus = outputPanel("Native video compression demo ready")

        val sdkFfmpegStatus = outputPanel("SDK linked FFmpeg video editor demo ready")

        val webmPreview = MpWebmEmojiPlayerView(this).apply {
            adjustViewBounds = false
            scaleType = ImageView.ScaleType.FIT_CENTER
            setBackgroundColor(0xFFE5E7EB.toInt())
            minimumHeight = dp(180)
            layoutParams = fixedPreviewLayoutParams(180)
            playerController.addFrameListener { _, frameIndex ->
                post {
                    webmRenderedFrames += 1
                    webmStatus.text = "WebM frame rendered: $frameIndex, total=$webmRenderedFrames"
                }
            }
            playerController.onStatusChanged = { message ->
                runOnUiThread {
                    webmStatus.text = message
                }
            }
        }
        this.webmEmojiPreview = webmPreview

        val playWebmButton = Button(this).apply {
            text = "Load WebM via SDK Frames"
            setOnClickListener {
                webmRenderedFrames = 0
                webmPreview.stop()
                webmStatus.text = "Loading WebM custom emoji via SDK..."
                Thread {
                    try {
                        val manager = ensureMediaDemoFileManager()
                        val capabilities = webmPreview.playerController.requireWebmVp9Decoder(manager)
                        val localWebm = File(cacheDir, "WEBM_AgADLT8AAgiT0Uk.webm")
                        assets.open("animation_emoji/WEBM_AgADLT8AAgiT0Uk.webm").use { input ->
                            localWebm.outputStream().use { output ->
                                input.copyTo(output)
                            }
                        }
                        val manifest = runBlocking {
                            val fileId = manager.importLocalMediaFile(
                                localWebm.absolutePath,
                                "android-demo-webm-custom-emoji",
                            )
                            runCatching {
                                manager.decodeCachedWebmRgbaFrameSequenceJson(fileId, 120u, 33u)
                            }.getOrElse { rgbaError ->
                                runOnUiThread {
                                    webmStatus.text = "RGBA WebM sequence unavailable, falling back to PNG: ${rgbaError.message}"
                                }
                                manager.decodeCachedWebmFrameSequenceJson(fileId, 120u, 33u)
                            }
                        }
                        runOnUiThread {
                            try {
                                webmStatus.text = "FFmpeg media engine ready: ${capabilities.engine}"
                                val sequence = webmPreview.loadFrameSequence(manifest, autoplay = false)
                                webmPreview.setPlayerVisible(true)
                                webmPreview.play()
                                webmStatus.text = "Loaded WebM custom emoji via SDK frames: ${sequence.frames.size} frames"
                            } catch (t: Throwable) {
                                webmStatus.text = "WebM player load failed: ${t.message}"
                                Log.e(TAG, "Failed to load WebM custom emoji manifest into player", t)
                            }
                        }
                    } catch (t: Throwable) {
                        runOnUiThread {
                            webmStatus.text = "WebM SDK frame playback failed: ${t.message}"
                            Log.e(TAG, "Failed to load WebM custom emoji through SDK frames", t)
                        }
                    }
                }
                    .apply { name = "mp-demo-load-webm" }
                    .start()
            }
        }

        val pauseWebmButton = Button(this).apply {
            text = "Pause WebM"
            setOnClickListener {
                webmPreview.pause()
            }
        }

        val stopWebmButton = Button(this).apply {
            text = "Stop WebM"
            setOnClickListener {
                webmPreview.stop()
            }
        }

        val nativeMediaSection = sectionContainer()
        val nativeVideoTitle = sectionTitle("Native Media")
        val nativeVideoSubtitle = subsectionTitle("Video Compression / MP4 Transcode")

        val generatedVideoTextureView = TextureView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
            surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                override fun onSurfaceTextureAvailable(surfaceTexture: SurfaceTexture, width: Int, height: Int) {
                    generatedVideoSurface?.release()
                    generatedVideoSurface = Surface(surfaceTexture)
                    playPendingGeneratedVideo()
                }

                override fun onSurfaceTextureSizeChanged(surfaceTexture: SurfaceTexture, width: Int, height: Int) = Unit

                override fun onSurfaceTextureDestroyed(surfaceTexture: SurfaceTexture): Boolean {
                    releaseGeneratedVideoPlayer()
                    generatedVideoSurface?.release()
                    generatedVideoSurface = null
                    return true
                }

                override fun onSurfaceTextureUpdated(surfaceTexture: SurfaceTexture) {
                    generatedVideoPosterView?.visibility = View.GONE
                }
            }
        }
        val generatedVideoPosterView = ImageView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
            scaleType = ImageView.ScaleType.FIT_CENTER
            setBackgroundColor(0xFF111827.toInt())
        }
        val generatedVideoPreview = FrameLayout(this).apply {
            minimumHeight = dp(220)
            layoutParams = fixedPreviewLayoutParams(220)
            setBackgroundColor(0xFF111827.toInt())
            addView(generatedVideoTextureView)
            addView(generatedVideoPosterView)
        }
        this.generatedVideoPreviewContainer = generatedVideoPreview
        this.generatedVideoTextureView = generatedVideoTextureView
        this.generatedVideoPosterView = generatedVideoPosterView

        val nativeVideoQualitySelector = Spinner(this).apply {
            adapter = ArrayAdapter(
                this@AndroidExampleActivity,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("very_high", "high", "medium", "low", "very_low"),
            )
            setSelection(2)
        }

        val nativeVideoResolutionSelector = Spinner(this).apply {
            adapter = ArrayAdapter(
                this@AndroidExampleActivity,
                android.R.layout.simple_spinner_dropdown_item,
                listOf("240p", "360p", "480p", "720p", "1080p"),
            )
            setSelection(3)
        }

        val runNativeVideoCompressionButton = Button(this).apply {
            text = "Run Native Video Compression"
            setOnClickListener {
                runNativeVideoMediaDemo(
                    status = nativeVideoStatus,
                    mode = "compression",
                    outputName = "mp-demo-compressed.mp4",
                    quality = nativeVideoQualitySelector.selectedItem.toString(),
                    keepOriginalResolution = false,
                    resolutionPreset = nativeVideoResolutionSelector.selectedItem.toString(),
                )
            }
        }

        val runNativeVideoTranscodeButton = Button(this).apply {
            text = "Run Native MP4 Transcode"
            setOnClickListener {
                runNativeVideoMediaDemo(
                    status = nativeVideoStatus,
                    mode = "transcode",
                    outputName = "mp-demo-transcoded.mp4",
                    quality = nativeVideoQualitySelector.selectedItem.toString(),
                    keepOriginalResolution = false,
                    resolutionPreset = nativeVideoResolutionSelector.selectedItem.toString(),
                )
            }
        }

        val cancelNativeVideoCompressionButton = Button(this).apply {
            text = "Cancel Native Compression"
            setOnClickListener {
                nativeVideoCompressionHandle?.cancel()
                nativeVideoStatus.text = "Native video compression cancel requested"
            }
        }

        val runSdkFfmpegCompressionButton = Button(this).apply {
            text = "Run SDK FFmpeg Compression"
            setOnClickListener {
                runSdkFfmpegVideoEditorDemo(
                    status = sdkFfmpegStatus,
                    mode = "compression",
                    op = "scale",
                    quality = nativeVideoQualitySelector.selectedItem.toString(),
                    resolutionPreset = nativeVideoResolutionSelector.selectedItem.toString(),
                )
            }
        }

        val runSdkFfmpegTranscodeButton = Button(this).apply {
            text = "Run SDK FFmpeg Transcode"
            setOnClickListener {
                runSdkFfmpegVideoEditorDemo(
                    status = sdkFfmpegStatus,
                    mode = "transcode",
                    op = "transcode",
                    quality = nativeVideoQualitySelector.selectedItem.toString(),
                    resolutionPreset = nativeVideoResolutionSelector.selectedItem.toString(),
                )
            }
        }

        layout.addView(status)
        layout.addView(validateButton)
        layout.addView(injectE2eeMappingButton)

        p2pSection.addView(p2pTitle)
        p2pSection.addView(p2pSubtitle)
        p2pSection.addView(p2pStatus)
        p2pSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("1. Choose This Phone"))
                addView(horizontalControls(p2pUsePhoneAButton, p2pUsePhoneBButton))
                addView(p2pRoleStatus)
                addView(fieldGroup("App ID", p2pAppId))
                addView(labelText("Local account / device"))
                addView(horizontalControls(p2pLocalAccount, p2pLocalDevice))
                addView(fieldGroup("Backend URL", p2pServerUrl))
            },
        )
        p2pSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("2. Start And Connect"))
                addView(p2pStartButton)
                addView(horizontalControls(p2pStartLanDiscoveryButton, p2pRefreshLanDiscoveryButton))
                addView(horizontalControls(p2pStopLanDiscoveryButton, p2pDisconnectButton))
                addView(p2pDiscoveryStatus)
                addView(p2pDiscoveryPeers)
            },
        )
        p2pSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("3. Chat"))
                addView(p2pSelectedPeer)
                addView(fieldGroup("Message", p2pMessage))
                addView(horizontalControls(p2pSendButton, p2pRefreshInboxButton))
                addView(p2pMessages)
            },
        )
        p2pSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("Advanced"))
                addView(horizontalControls(p2pBuildButton, p2pConnectButton))
            },
        )
        layout.addView(p2pSection)

        fileResourceSection.addView(fileResourceTitle)
        fileResourceSection.addView(fileResourceSubtitle)
        fileResourceSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("1. Import Or Upload"))
                addView(horizontalControls(fileResourcePrepareButton, fileResourceUploadButton))
                addView(fileResourceStatus)
            },
        )
        fileResourceSection.addView(
            cardPanel().apply {
                addView(subsectionTitle("2. Resolve By File ID"))
                addView(horizontalControls(fileResourceResolveButton, fileResourceMediaButton))
                addView(fileResourceVideoButton)
            },
        )
        layout.addView(fileResourceSection)

        animationSection.addView(animationTitle)
        animationSection.addView(animationPreview)
        animationSection.addView(animationStatus)
        animationSection.addView(horizontalControls(loadTgsButton, playTgsButton))
        animationSection.addView(horizontalControls(pauseTgsButton, stopTgsButton))
        animationSection.addView(horizontalControls(visibilityButton, cacheStatsButton))
        animationSection.addView(webmTitle)
        animationSection.addView(webmPreview)
        animationSection.addView(webmStatus)
        animationSection.addView(horizontalControls(playWebmButton, pauseWebmButton))
        animationSection.addView(stopWebmButton)
        layout.addView(animationSection)

        nativeMediaSection.addView(nativeVideoTitle)
        nativeMediaSection.addView(nativeVideoSubtitle)
        nativeMediaSection.addView(generatedVideoPreview)
        nativeMediaSection.addView(nativeVideoStatus)
        nativeMediaSection.addView(sdkFfmpegStatus)
        nativeMediaSection.addView(labelText("Quality"))
        nativeMediaSection.addView(nativeVideoQualitySelector)
        nativeMediaSection.addView(labelText("Resolution"))
        nativeMediaSection.addView(nativeVideoResolutionSelector)
        nativeMediaSection.addView(runNativeVideoCompressionButton)
        nativeMediaSection.addView(runNativeVideoTranscodeButton)
        nativeMediaSection.addView(runSdkFfmpegCompressionButton)
        nativeMediaSection.addView(runSdkFfmpegTranscodeButton)
        nativeMediaSection.addView(cancelNativeVideoCompressionButton)
        layout.addView(nativeMediaSection)

        setContentView(scrollView)
    }

    private fun sectionContainer(): LinearLayout =
        LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(16), dp(16), dp(16))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(12)
                bottomMargin = dp(12)
            }
            background = roundedDrawable(COLOR_SURFACE, dp(12), COLOR_BORDER)
        }

    private fun sectionTitle(text: String): TextView =
        TextView(this).apply {
            this.text = text
            textSize = 20f
            setTextColor(COLOR_TEXT)
            setTypeface(typeface, Typeface.BOLD)
            includeFontPadding = false
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(8)
            }
        }

    private fun subsectionTitle(text: String): TextView =
        TextView(this).apply {
            this.text = text
            textSize = 15f
            setTextColor(COLOR_TEXT)
            setTypeface(typeface, Typeface.BOLD)
            includeFontPadding = false
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(10)
            }
        }

    private fun supportingText(text: String): TextView =
        TextView(this).apply {
            this.text = text
            textSize = 13f
            setTextColor(COLOR_MUTED)
            setLineSpacing(dp(2).toFloat(), 1.0f)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                bottomMargin = dp(12)
            }
        }

    private fun labelText(text: String): TextView =
        TextView(this).apply {
            this.text = text
            textSize = 12f
            setTextColor(COLOR_MUTED)
            setTypeface(typeface, Typeface.BOLD)
            includeFontPadding = false
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(8)
                bottomMargin = dp(4)
            }
        }

    private fun fieldGroup(label: String, input: EditText): LinearLayout =
        LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(labelText(label))
            addView(input)
        }

    private fun demoInput(hint: String, value: String, inputType: Int): EditText =
        EditText(this).apply {
            this.hint = hint
            setSingleLine(true)
            setText(value)
            this.inputType = inputType
            textSize = 15f
            setTextColor(COLOR_TEXT)
            setHintTextColor(COLOR_MUTED)
            setSelectAllOnFocus(false)
            setPadding(dp(12), 0, dp(12), 0)
            minHeight = dp(48)
            background = roundedDrawable(COLOR_SURFACE, dp(8), COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(48),
            ).apply {
                bottomMargin = dp(8)
            }
        }

    private fun primaryButton(text: String): Button =
        styledButton(text, COLOR_PRIMARY, Color.WHITE, COLOR_PRIMARY)

    private fun secondaryButton(text: String): Button =
        styledButton(text, COLOR_SURFACE, COLOR_TEXT, COLOR_BORDER)

    private fun styledButton(text: String, backgroundColor: Int, textColor: Int, borderColor: Int): Button =
        Button(this).apply {
            this.text = text
            isAllCaps = false
            textSize = 14f
            setTypeface(typeface, Typeface.BOLD)
            setTextColor(textColor)
            minHeight = dp(48)
            minimumHeight = dp(48)
            setPadding(dp(10), 0, dp(10), 0)
            background = roundedDrawable(backgroundColor, dp(8), borderColor)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(48),
            ).apply {
                topMargin = dp(6)
                bottomMargin = dp(6)
            }
        }

    private fun cardPanel(): LinearLayout =
        LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(12), dp(12), dp(12))
            background = roundedDrawable(COLOR_SUBTLE_SURFACE, dp(10), COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(10)
            }
        }

    private fun statusPanel(text: String, accentColor: Int): TextView =
        outputPanel(text).apply {
            setTextColor(COLOR_TEXT)
            background = roundedDrawable(0xFFEFF6FF.toInt(), dp(10), accentColor)
        }

    private fun outputPanel(text: String): TextView =
        TextView(this).apply {
            this.text = text
            textSize = 13f
            setTextColor(COLOR_TEXT)
            setPadding(dp(12), dp(10), dp(12), dp(10))
            setLineSpacing(dp(2).toFloat(), 1.0f)
            background = roundedDrawable(COLOR_SURFACE, dp(8), COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(8)
                bottomMargin = dp(8)
            }
        }

    private fun peerListPanel(): LinearLayout =
        LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            background = roundedDrawable(COLOR_SURFACE, dp(8), COLOR_BORDER)
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(8)
                bottomMargin = dp(8)
            }
        }

    private fun roundedDrawable(fillColor: Int, radiusPx: Int, strokeColor: Int): GradientDrawable =
        GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            setColor(fillColor)
            cornerRadius = radiusPx.toFloat()
            setStroke(dp(1), strokeColor)
        }

    private fun horizontalControls(vararg controls: View): LinearLayout =
        LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            controls.forEach { control ->
                addView(
                    control,
                    LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                        val index = controls.indexOf(control)
                        if (index < controls.lastIndex) {
                            marginEnd = dp(8)
                        }
                    },
                )
            }
        }

    private fun fixedPreviewLayoutParams(heightDp: Int): LinearLayout.LayoutParams =
        LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            dp(heightDp),
        ).apply {
            topMargin = dp(8)
            bottomMargin = dp(8)
        }

    private fun dp(value: Int): Int =
        (value * resources.displayMetrics.density).toInt()

    private fun suggestedP2pAccountId(): Long =
        if (stableDemoInstallId().hashCode() and 1 == 0) 7001L else 7002L

    private fun suggestedP2pDeviceId(): Long =
        if (suggestedP2pAccountId() == 7001L) 1L else 2L

    private fun applyP2pPresetForAccount(
        localAccount: EditText,
        localDevice: EditText,
        recipient: EditText,
        accountId: Long,
    ) {
        val localDeviceId = if (accountId == 7001L) 1L else 2L
        val recipientAccountId = if (accountId == 7001L) 7002L else 7001L
        localAccount.setText(accountId.toString())
        localDevice.setText(localDeviceId.toString())
        recipient.setText(recipientAccountId.toString())
    }

    private fun currentP2pRoleText(
        localAccountText: String,
        localDeviceText: String,
        recipientText: String,
    ): String {
        val localAccount = localAccountText.trim()
        val localDevice = localDeviceText.trim()
        val recipient = recipientText.trim()
        return "This phone: account=$localAccount device=$localDevice\nOther phone: account=$recipient\nUse different account/device values on the two phones."
    }

    private fun p2pPeerKey(peer: JSONObject): String =
        "${peer.getLong("account_id")}:${peer.getLong("device_id")}"

    private fun p2pPeerLabel(peer: JSONObject): String =
        "account=${peer.getLong("account_id")} device=${peer.getLong("device_id")}"

    private fun currentSelectedP2pPeer(): JSONObject? =
        p2pSelectedPeerKey?.let { p2pLanDiscoveredPeers[it] }

    private fun renderP2pPeerList(peerList: LinearLayout, status: TextView) {
        peerList.removeAllViews()
        peerList.addView(labelText("Discovered nodes"))
        if (p2pLanDiscoveredPeers.isEmpty()) {
            peerList.addView(
                supportingText("No nodes yet. Tap Start Chat on both phones. If it stays empty, check same Wi-Fi and router AP isolation."),
            )
            return
        }

        p2pLanDiscoveredPeers.values.forEach { peer ->
            val key = p2pPeerKey(peer)
            val connected = p2pConnectedPeerKeys.contains(key)
            val selected = p2pSelectedPeerKey == key
            val buttonText = when {
                selected -> "Selected"
                connected -> "Use"
                else -> "Connect"
            }
            val peerInfo = outputPanel(
                "${p2pPeerLabel(peer)}\n${peer.optString("endpoint_id", "endpoint unknown")}",
            )
            val action = if (connected) secondaryButton(buttonText) else primaryButton(buttonText)
            action.isEnabled = !selected
            action.setOnClickListener {
                queueP2pChatAction {
                    connectP2pDiscoveredPeer(peer, status)
                    renderP2pPeerList(peerList, status)
                }
            }
            peerList.addView(horizontalControls(peerInfo, action))
        }
    }

    /** Queues a chat action for the Activity's current transport. */
    private fun queueP2pChatAction(action: suspend () -> Unit) {
        sdkScope.launch { p2pChatMutex.withLock { action() } }
    }

    /** Registers the selected peer before enabling sends to it. */
    private suspend fun connectP2pDiscoveredPeer(peer: JSONObject, status: TextView) {
        try {
            val p2p = p2pChatService ?: throw IllegalStateException("Tap Start Chat before connecting a node.")
            val key = p2pPeerKey(peer)
            if (!p2pConnectedPeerKeys.contains(key)) {
                p2p.registerDiscoveryPeerJson(peer.toString())
                p2pConnectedPeerKeys.add(key)
                Log.i(TAG, "P2P peer registered")
            }
            p2pSelectedPeerKey = key
            p2pRecipientInput?.setText(peer.getLong("account_id").toString())
            p2pSelectedPeerStatus?.text = "Selected node: ${p2pPeerLabel(peer)}"
            status.text = "Connected to ${p2pPeerLabel(peer)}. You can send a message now."
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            status.text = "Connect node failed: ${t.message}"
            Log.e(TAG, "Failed to connect P2P discovered peer", t)
        }
    }

    private suspend fun buildP2pChatClient(
        serverUrl: String,
        appIdText: String,
        localAccountText: String,
        localDeviceText: String,
        status: TextView,
        messages: TextView,
    ): Unit = sdkSetupMutex.withLock {
        val endpoint = resolveP2pDemoEndpoint(serverUrl)
        val appId = appIdText.trim().toLongOrNull()
        if (appId == null) {
            status.text = "P2P config invalid: numeric app ID is required"
            return
        }
        val localAccountId = localAccountText.trim().toLongOrNull()
        val localDeviceId = localDeviceText.trim().toLongOrNull()
        if (localAccountId == null || localDeviceId == null || localDeviceId <= 0) {
            status.text = "P2P config invalid: numeric local account and positive device ID are required"
            return
        }
        if (p2pRecipientInput?.text?.toString()?.trim() == localAccountId.toString()) {
            status.text = "P2P config invalid: the other phone must use a different account/device preset."
            return
        }

        try {
            closeP2pChatClient()
            val config = createP2pChatDemoConfig(filesDir.absolutePath, appId, endpoint)
            val resolvedEndpoint = resolveP2pMessagingEndpoint(config)
            if (isP2pAutoDiscoveryEndpoint(resolvedEndpoint)) {
                val endpointId = createLocalP2pDemoEndpointId(appId, localAccountId, localDeviceId)
                val p2p = P2pChatService(appId, localAccountId, localDeviceId, endpointId)
                p2pChatService = p2p
                p2p.start()
                p2p.advertiseLocalPeer("demo-room-$appId")
                p2pLocalAppId = appId
                p2pAutoDiscoveryMode = true
                p2pRecentMessages.clear()
                messages.text = "Recent messages: -"
                val capability = p2p.capability()
                startP2pInboxAutoRefresh(status, messages)
                status.text = "P2P auto-discovery running: appId=$appId account=$localAccountId device=$localDeviceId endpoint=$endpointId direct=${capability.directP2pSupported} relay=${capability.relaySupported} ticket=${p2p.localEndpointTicket()} backend=not used"
                return
            }
            val client = initializeClient(config)
            sdkClient = client
            val authManager = client.getAuthManager()
            val messagingClient = MessagingClient.create(resolvedEndpoint, authManager)

            p2pAuthManager = authManager
            p2pMessagingClient = messagingClient
            p2pMessageListener = object : MessageListener {
                override fun onMessage(message: Message) {
                    runOnUiThread {
                        appendP2pMessage(messages, "${message.sender} -> ${message.recipient}: ${message.content}")
                    }
                }

                override fun onMessageDeleted(messageId: String) = Unit

                override fun onMessageDeliveryReceipt(messageId: String, deliveredAt: ULong) {
                    runOnUiThread { appendP2pMessage(messages, "delivered: $messageId") }
                }

                override fun onMessageReadReceipt(messageId: String, userId: String, readAt: ULong) {
                    runOnUiThread { appendP2pMessage(messages, "read: $messageId by $userId") }
                }

                override fun onMessageUpdated(message: Message) {
                    runOnUiThread {
                        appendP2pMessage(messages, "updated ${message.id}: ${message.content}")
                    }
                }

                override fun onTypingIndicator(userId: String, isTyping: Boolean) = Unit
            }
            p2pConnectionStateListener = object : ConnectionStateListener {
                override fun onConnectionError(errorMessage: String) {
                    runOnUiThread { status.text = "P2P connection error: $errorMessage" }
                }

                override fun onNetworkQualityChanged(qualityScore: Double) = Unit

                override fun onReconnectAttempt(attemptNumber: UInt, maxAttempts: UInt) {
                    runOnUiThread { status.text = "P2P reconnecting: $attemptNumber/$maxAttempts" }
                }

                override fun onStateChange(state: ConnectionState) {
                    runOnUiThread { status.text = "P2P connection state: $state" }
                }
            }
            messagingClient.setMessageListener(p2pMessageListener!!)
            messagingClient.setConnectionStateListener(p2pConnectionStateListener!!)
            p2pRecentMessages.clear()
            messages.text = "Recent messages: -"
            val source = if (isP2pAutoDiscoveryEndpoint(resolvedEndpoint)) "auto-discovery" else "manual-override"
            status.text = "P2P client ready: appId=$appId source=$source endpoint=$resolvedEndpoint"
        } catch (cancelled: CancellationException) {
            closeP2pChatClient()
            throw cancelled
        } catch (t: Throwable) {
            closeP2pChatClient()
            status.text = "P2P client build failed: ${t.message}"
            Log.e(TAG, "Failed to build P2P chat demo client", t)
        }
    }

    private fun initializeAndroidRuntimeForP2p(status: TextView): Boolean {
        val runtimeStatus = MpAndroidRuntime.initialize(applicationContext)
        p2pRuntimeReady = runtimeStatus.initialized
        status.text = when {
            runtimeStatus.initialized && runtimeStatus.alreadyInitialized ->
                "Runtime ready: already initialized. Tap Start P2P on both devices."
            runtimeStatus.initialized ->
                "Runtime ready. Tap Start P2P on both devices."
            else ->
                "Runtime failed: ${runtimeStatus.error ?: "unknown error"}"
        }
        return runtimeStatus.initialized
    }

    private suspend fun startP2pGuidedFlow(
        serverUrl: String,
        appIdText: String,
        localAccountText: String,
        localDeviceText: String,
        status: TextView,
        messages: TextView,
        discoveryStatus: TextView,
        peerList: LinearLayout,
    ) {
        if (!initializeAndroidRuntimeForP2p(status)) {
            return
        }
        if (!ensureLanDiscoveryPermission(status)) {
            return
        }

        buildP2pChatClient(
            serverUrl = serverUrl,
            appIdText = appIdText,
            localAccountText = localAccountText,
            localDeviceText = localDeviceText,
            status = status,
            messages = messages,
        )
        if (p2pChatService == null && p2pMessagingClient == null) {
            status.text = "Start P2P failed: chat service was not created"
            return
        }

        startLanDiscovery(
            appIdText = appIdText,
            localAccountText = localAccountText,
            localDeviceText = localDeviceText,
            status = discoveryStatus,
            peerList = peerList,
        )
        if (p2pDiscoveryService != null) {
            status.text = "Chat ready. Pick a discovered node and tap Connect."
        }
    }

    /** Waits for the selected legacy messaging transport to connect. */
    private suspend fun connectP2pChat(status: TextView) {
        try {
            if (p2pAutoDiscoveryMode) {
                val p2p = p2pChatService ?: throw IllegalStateException("Build P2P auto-discovery service first")
                val capability = p2p.capability()
                status.text = "P2P auto-discovery running: direct=${capability.directP2pSupported} relay=${capability.relaySupported} ticket=${p2p.localEndpointTicket()} backend=not used"
                return
            }
            val client = p2pMessagingClient ?: throw IllegalStateException("Build P2P client first")
            client.connect()
            status.text = "P2P connecting..."
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            status.text = "P2P connect failed: ${t.message}"
            Log.e(TAG, "Failed to connect P2P chat", t)
        }
    }

    /** Waits for the local chat endpoint to stop before refreshing the UI. */
    private suspend fun disconnectP2pChat(status: TextView) {
        closeP2pChatClient()
        p2pPeerListContainer?.let { renderP2pPeerList(it, status) }
        status.text = "P2P disconnected"
    }

    /** Sends a message and displays the transport acknowledgement. */
    private suspend fun sendP2pChatMessage(
        content: String,
        status: TextView,
        messages: TextView,
    ) {
        if (content.isBlank()) {
            status.text = "P2P send invalid: message is required"
            return
        }

        try {
            if (p2pAutoDiscoveryMode) {
                val p2p = p2pChatService ?: throw IllegalStateException("Build P2P auto-discovery service first")
                val selectedPeer = currentSelectedP2pPeer()
                    ?: throw IllegalStateException("Select a connected node from the node list first.")
                val selectedKey = p2pPeerKey(selectedPeer)
                if (!p2pConnectedPeerKeys.contains(selectedKey)) {
                    throw IllegalStateException("Selected node is not connected. Tap Connect on that node first.")
                }
                val recipientId = selectedPeer.getLong("account_id")
                val deviceId = selectedPeer.getLong("device_id")
                val ack = p2p.sendTextToPeer(
                    recipientId,
                    deviceId,
                    content,
                    selectedPeer.getString("endpoint_ticket"),
                )
                appendP2pMessage(messages, "me -> $recipientId/$deviceId: $content (#${ack.traceId})")
                Log.i(TAG, "P2P message sent recipient=$recipientId device=$deviceId trace=${ack.traceId}")
                status.text = "Message sent to ${p2pPeerLabel(selectedPeer)}"
                return
            }
            val recipientId = p2pRecipientInput?.text?.toString()?.trim()?.toLongOrNull()
                ?: throw IllegalStateException("Recipient account is required")
            val client = p2pMessagingClient ?: throw IllegalStateException("Build P2P client first")
            val peer = PeerId(PeerType.USER, recipientId, 0L)
            val messageId = client.sendMessageToPeer(peer, content)
            appendP2pMessage(messages, "me -> $recipientId: $content (#$messageId)")
            status.text = "P2P message sent: $messageId"
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            status.text = "P2P send failed: ${t.message}"
            Log.e(TAG, "Failed to send P2P chat message", t)
        }
    }

    /** Awaits one inbox batch for a manual refresh or a background poll. */
    private suspend fun refreshP2pAutoDiscoveryInbox(
        status: TextView,
        messages: TextView,
        automatic: Boolean = false,
    ) {
        try {
            val p2p = p2pChatService ?: throw IllegalStateException("Build P2P auto-discovery service first")
            val inboundJson = p2p.drainInboundTextMessagesJson()
            val inbound = org.json.JSONArray(inboundJson)
            if (inbound.length() == 0) {
                if (!automatic) status.text = "P2P inbox empty: backend=not used"
                return
            }
            for (index in 0 until inbound.length()) {
                val message = inbound.getJSONObject(index)
                appendP2pMessage(
                    messages,
                    "${message.getLong("sender_account_id")} -> me: ${message.getString("content")} (#${message.getString("trace_id")})",
                )
            }
            status.text = if (automatic) {
                "Received ${inbound.length()} P2P message(s)"
            } else {
                "P2P inbox refreshed: ${inbound.length()} message(s), backend=not used"
            }
            Log.i(TAG, "P2P inbox refreshed count=${inbound.length()}")
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            if (!automatic) status.text = "P2P inbox refresh failed: ${t.message}"
            Log.e(TAG, "Failed to refresh P2P auto-discovery inbox", t)
        }
    }

    /** Starts one coroutine for inbox polling until the chat transport is closed. */
    private fun startP2pInboxAutoRefresh(status: TextView, messages: TextView) {
        stopP2pInboxAutoRefresh()
        p2pInboxPollJob = sdkScope.launch {
            while (isActive) {
                delay(1_000L)
                p2pChatMutex.withLock {
                    if (p2pAutoDiscoveryMode && p2pChatService != null) {
                        refreshP2pAutoDiscoveryInbox(status, messages, automatic = true)
                    }
                }
            }
        }
    }

    /** Cancels the Activity's current inbox polling coroutine. */
    private fun stopP2pInboxAutoRefresh() {
        p2pInboxPollJob?.cancel()
        p2pInboxPollJob = null
    }

    private fun appendP2pMessage(messages: TextView, line: String) {
        p2pRecentMessages.addLast(line)
        while (p2pRecentMessages.size > 6) {
            p2pRecentMessages.removeFirst()
        }
        messages.text = "Recent messages:\n" + p2pRecentMessages.joinToString("\n")
    }

    /** Starts the requested instance after the previous discovery operation finishes. */
    private suspend fun startLanDiscovery(
        appIdText: String,
        localAccountText: String,
        localDeviceText: String,
        status: TextView,
        peerList: LinearLayout,
    ): Unit = p2pDiscoveryMutex.withLock {
        val appId = appIdText.trim().toLongOrNull()
        if (appId == null) {
            status.text = "LAN discovery invalid: numeric app ID is required"
            return
        }
        val localAccountId = localAccountText.trim().toLongOrNull()
        val localDeviceId = localDeviceText.trim().toLongOrNull()
        if (localAccountId == null || localDeviceId == null || localDeviceId <= 0) {
            status.text = "LAN discovery invalid: numeric local account and positive device ID are required"
            return
        }
        if (p2pRecipientInput?.text?.toString()?.trim() == localAccountId.toString()) {
            status.text = "LAN discovery invalid: recipient must be a different account. Choose Phone A on one device and Phone B on the other."
            return
        }
        if (!ensureLanDiscoveryPermission(status)) {
            return
        }
        if (!p2pRuntimeReady && !initializeAndroidRuntimeForP2p(status)) {
            return
        }

        try {
            closeP2pDiscoveryService()
            val endpointId = p2pChatService?.localEndpointTicket()
                ?: createLocalP2pDemoEndpointId(appId, localAccountId, localDeviceId)
            val service = P2pDiscoveryService(appId, localAccountId, localDeviceId, endpointId)
            p2pDiscoveryService = service
            acquireP2pMulticastLock()
            service.start()
            p2pLocalAppId = appId
            p2pDiscoveryUpdates.clear()
            p2pLanDiscoveredPeers.clear()
            val local = JSONObject(service.localAdvertisementJson())
            Log.i(TAG, "P2P LAN started local=$local")
            status.text =
                "LAN discovery running: appId=${local.getLong("app_id")} account=$localAccountId device=$localDeviceId endpoint=${local.getString("endpoint_id")}"
            refreshLanDiscovery(status, peerList)
        } catch (cancelled: CancellationException) {
            closeP2pDiscoveryService()
            throw cancelled
        } catch (t: Throwable) {
            closeP2pDiscoveryService()
            status.text = "LAN discovery start failed: ${t.message}"
            Log.e(TAG, "Failed to start P2P LAN discovery", t)
        }
    }

    private fun ensureLanDiscoveryPermission(status: TextView): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return true
        }
        val permission = Manifest.permission.NEARBY_WIFI_DEVICES
        if (ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED) {
            return true
        }
        ActivityCompat.requestPermissions(this, arrayOf(permission), REQUEST_P2P_LAN_PERMISSION)
        status.text = "LAN discovery permission requested. Allow Nearby devices, then tap Start LAN again."
        return false
    }

    private fun createLocalP2pDemoEndpointId(
        appId: Long,
        localAccountId: Long,
        localDeviceId: Long,
    ): String =
        createP2pDemoEndpointId(
            modelName = Build.MODEL,
            androidId = Settings.Secure.getString(contentResolver, Settings.Secure.ANDROID_ID),
            installId = stableDemoInstallId(),
            appId = appId,
            localAccountId = localAccountId,
            localDeviceId = localDeviceId,
        )

    private fun stableDemoInstallId(): String {
        val key = "p2p_demo_install_id"
        demoPreferences.getString(key, null)?.let { return it }
        val generated = UUID.randomUUID().toString()
        demoPreferences.edit().putString(key, generated).apply()
        return generated
    }

    /** Waits for shutdown before updating the controls. */
    private suspend fun stopLanDiscovery(status: TextView): Unit = p2pDiscoveryMutex.withLock {
        closeP2pDiscoveryService()
        status.text = "LAN discovery stopped"
    }

    /** Reads the peer and event snapshot while the caller holds the discovery mutex. */
    private suspend fun refreshLanDiscovery(status: TextView, peerList: LinearLayout) {
        try {
            val service = p2pDiscoveryService ?: throw IllegalStateException("Start LAN discovery first")
            val updates = JSONArray(service.drainUpdatesJson())
            for (index in 0 until updates.length()) {
                val update = updates.getJSONObject(index)
                val payload = JSONObject(update.getString("payload_json"))
                appendP2pDiscoveryUpdate(
                    "${update.getString("kind")} app=${payload.optLong("app_id")} at=${payload.optLong("date")}",
                )
            }

            val peerArray = JSONArray(service.discoveredPeersJson())
            p2pLanDiscoveredPeers.clear()
            for (index in 0 until peerArray.length()) {
                val peer = peerArray.getJSONObject(index)
                p2pLanDiscoveredPeers[p2pPeerKey(peer)] = peer
            }
            if (p2pSelectedPeerKey != null && !p2pLanDiscoveredPeers.containsKey(p2pSelectedPeerKey)) {
                p2pSelectedPeerKey = null
                p2pSelectedPeerStatus?.text = "Selected node: none"
            }
            renderP2pPeerList(peerList, status)
            Log.i(
                TAG,
                "P2P LAN refresh updates=${updates.length()} peers=${peerArray.length()} selected=$p2pSelectedPeerKey connected=${p2pConnectedPeerKeys.joinToString()}",
            )
            status.text = if (p2pDiscoveryUpdates.isEmpty()) {
                if (peerArray.length() == 0) {
                    "No nodes found yet. Keep Start Chat open on both phones, same Wi-Fi, AP isolation off."
                } else {
                    "Found ${peerArray.length()} node(s). Tap Connect on one node."
                }
            } else {
                "LAN updates:\n" + p2pDiscoveryUpdates.joinToString("\n")
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            status.text = "LAN discovery refresh failed: ${t.message}"
            Log.e(TAG, "Failed to refresh P2P LAN discovery updates", t)
        }
    }

    private fun appendP2pDiscoveryUpdate(line: String) {
        p2pDiscoveryUpdates.addLast(line)
        while (p2pDiscoveryUpdates.size > 6) {
            p2pDiscoveryUpdates.removeFirst()
        }
    }

    private fun acquireP2pMulticastLock() {
        if (p2pMulticastLock?.isHeld == true) return
        val wifiManager = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        p2pMulticastLock = wifiManager.createMulticastLock("mp-p2p-discovery").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseP2pMulticastLock() {
        try {
            p2pMulticastLock?.takeIf { it.isHeld }?.release()
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to release P2P multicast lock", t)
        }
        p2pMulticastLock = null
    }

    /** Releases the discovery handle and Wi-Fi lock even when the Activity is destroyed. */
    private suspend fun closeP2pDiscoveryService() {
        val service = p2pDiscoveryService
        p2pDiscoveryService = null
        withContext(NonCancellable) {
            try {
                service?.stop()
            } catch (error: Exception) {
                Log.w(TAG, "LAN discovery stop failed", error)
            } finally {
                releaseP2pMulticastLock()
                service?.close()
            }
        }
    }

    /** Closes the active chat transport even if the Activity scope was cancelled. */
    private suspend fun closeP2pChatClient() {
        stopP2pInboxAutoRefresh()
        val client = p2pMessagingClient
        val p2p = p2pChatService
        p2pMessagingClient = null
        p2pChatService = null
        p2pAutoDiscoveryMode = false
        p2pMessageListener = null
        p2pConnectionStateListener = null
        p2pAuthManager = null
        p2pConnectedPeerKeys.clear()
        p2pSelectedPeerKey = null
        p2pSelectedPeerStatus?.text = "Selected node: none"
        withContext(NonCancellable) {
            try {
                client?.disconnect()
            } finally {
                client?.close()
                try {
                    p2p?.stop()
                } catch (error: Exception) {
                    Log.w(TAG, "P2P transport stop failed", error)
                } finally {
                    p2p?.close()
                }
            }
        }
    }

    private fun showGeneratedVideoPreview(status: TextView, label: String, outputFile: File) {
        generatedVideoStatusSink = status
        pendingGeneratedVideoLabel = label
        pendingGeneratedVideoFile = outputFile
        generatedVideoPreviewContainer?.visibility = View.VISIBLE
        generatedVideoPosterView?.apply {
            visibility = View.VISIBLE
            setImageBitmap(extractGeneratedVideoPoster(outputFile))
        }
        status.text = "Preparing playback for $label output: ${outputFile.name}, ${outputFile.length()} bytes"
        playPendingGeneratedVideo()
    }

    private fun extractGeneratedVideoPoster(outputFile: File): android.graphics.Bitmap? =
        try {
            val retriever = MediaMetadataRetriever()
            try {
                retriever.setDataSource(outputFile.absolutePath)
                retriever.getFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
            } finally {
                retriever.release()
            }
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to extract generated video poster: ${outputFile.absolutePath}", t)
            null
        }

    private fun playPendingGeneratedVideo() {
        val outputFile = pendingGeneratedVideoFile ?: return
        val label = pendingGeneratedVideoLabel ?: "generated video"
        val surface = generatedVideoSurface ?: return
        val status = generatedVideoStatusSink
        releaseGeneratedVideoPlayer()
        try {
            val player = MediaPlayer().apply {
                setDataSource(outputFile.absolutePath)
                setSurface(surface)
                isLooping = true
                setVideoScalingMode(MediaPlayer.VIDEO_SCALING_MODE_SCALE_TO_FIT)
                setOnPreparedListener { preparedPlayer ->
                    preparedPlayer.start()
                    generatedVideoPosterView?.visibility = View.GONE
                    status?.text = "Playing $label output: ${outputFile.name}, ${outputFile.length()} bytes"
                }
                setOnVideoSizeChangedListener { _, width, height ->
                    Log.i(TAG, "Generated video size changed: ${width}x$height path=${outputFile.absolutePath}")
                }
                setOnErrorListener { _, what, extra ->
                    status?.text = "$label playback failed: what=$what extra=$extra file=${outputFile.name}"
                    Log.e(TAG, "Generated video playback failed: label=$label what=$what extra=$extra path=${outputFile.absolutePath}")
                    true
                }
                prepareAsync()
            }
            generatedVideoPlayer = player
        } catch (t: Throwable) {
            status?.text = "$label playback setup failed: ${t.message}"
            Log.e(TAG, "Failed to prepare generated video playback: ${outputFile.absolutePath}", t)
        }
    }

    private fun releaseGeneratedVideoPlayer() {
        generatedVideoPlayer?.let { player ->
            try {
                player.setOnPreparedListener(null)
                player.setOnErrorListener(null)
                player.stop()
            } catch (_: Throwable) {
                // Player may not be prepared yet.
            }
            try {
                player.release()
            } catch (_: Throwable) {
                // Best effort cleanup in example app.
            }
        }
        generatedVideoPlayer = null
    }

    private fun runNativeVideoMediaDemo(
        status: TextView,
        mode: String,
        outputName: String,
        quality: String,
        keepOriginalResolution: Boolean,
        resolutionPreset: String,
    ) {
        try {
            val input = File(cacheDir, "demos_video.mov")
            assets.open("media/demos_video.mov").use { inputStream ->
                input.outputStream().use { outputStream ->
                    inputStream.copyTo(outputStream)
                }
            }

            val output = File(cacheDir, outputName)
            if (output.exists()) {
                output.delete()
            }

            val compressor = MpNativeVideoCompressor(applicationContext)
            val capabilities = compressor.probeCapabilitiesJson()
            val requestJson = createNativeVideoCompressionDemoRequestJson(
                inputPath = input.absolutePath,
                outputPath = output.absolutePath,
                quality = quality,
                keepOriginalResolution = keepOriginalResolution,
                resolutionPreset = if (keepOriginalResolution) null else resolutionPreset,
            )
            status.text = "Native $mode started: $capabilities"
            nativeVideoCompressionHandle = compressor.startCompressionJson(
                requestJson = requestJson,
                onProgress = { progressJson ->
                    runOnUiThread {
                        status.text = "Native $mode progress: $progressJson"
                    }
                },
                completion = { resultJson ->
                    runOnUiThread {
                        nativeVideoCompressionHandle = null
                        updateGeneratedVideoPreview(status, mode, resultJson)
                        if (!resultJson.contains("\"status\":\"completed\"")) {
                            status.text = "Native $mode result: $resultJson"
                        }
                    }
                },
            )
        } catch (t: Throwable) {
            status.text = "Native $mode demo failed: ${t.message}"
            Log.e(TAG, "Failed to run native video $mode demo", t)
        }
    }

    private fun updateGeneratedVideoPreview(status: TextView, mode: String, resultJson: String) {
        try {
            val result = JSONObject(resultJson)
            if (result.optString("status") != "completed") return
            val outputPath = result.optString("output_path").ifBlank { return }
            val outputFile = File(outputPath)
            if (!outputFile.exists() || outputFile.length() <= 0L) {
                status.text = "Native $mode completed but output is missing: $outputPath"
                return
            }
            showGeneratedVideoPreview(status, "native $mode", outputFile)
        } catch (t: Throwable) {
            status.text = "Native $mode playback setup failed: ${t.message}"
            Log.e(TAG, "Failed to prepare generated video preview", t)
        }
    }

    private fun runSdkFfmpegVideoEditorDemo(
        status: TextView,
        mode: String,
        op: String,
        quality: String,
        resolutionPreset: String,
    ) {
        status.text = "SDK FFmpeg $mode preparing source..."
        Thread {
            try {
                val manager = ensureMediaDemoFileManager()
                val probeJson = manager.ffmpegProbeJson()
                val input = File(cacheDir, "demos_video.mov")
                assets.open("media/demos_video.mov").use { inputStream ->
                    input.outputStream().use { outputStream ->
                        inputStream.copyTo(outputStream)
                    }
                }
                val plan = createSdkFfmpegVideoEditorPlan(
                    preferredOp = op,
                    inputLocalPath = input.absolutePath,
                    quality = quality,
                    resolutionPreset = resolutionPreset,
                    probeJson = probeJson,
                )
                val fallback = plan.fallbackReason?.let { " ($it)" } ?: ""
                runOnUiThread {
                    status.text = "SDK FFmpeg $mode started: ${plan.op}/${plan.container}$fallback"
                }
                val progressListener = object : ProgressListener {
                    override fun onCancelled() {
                        runOnUiThread {
                            status.text = "SDK FFmpeg $mode cancelled"
                        }
                    }

                    override fun onCompleted() {
                        runOnUiThread {
                            status.text = "SDK FFmpeg $mode finalizing..."
                        }
                    }

                    override fun onError(errorMessage: String) {
                        runOnUiThread {
                            status.text = "SDK FFmpeg $mode progress error: $errorMessage"
                        }
                    }

                    override fun onProgress(current: ULong, total: ULong) {
                        val percent = if (total == 0uL) {
                            0uL
                        } else {
                            (current * 100uL) / total
                        }
                        runOnUiThread {
                            status.text = "SDK FFmpeg $mode progress: $percent%"
                        }
                    }

                    override fun onProgressWithSpeed(
                        current: ULong,
                        total: ULong,
                        speedBytesPerSec: Double,
                    ) {
                        onProgress(current, total)
                    }

                    override fun onStageChanged(stageName: String, stageDescription: String) {
                        runOnUiThread {
                            status.text = "SDK FFmpeg $mode stage: $stageName $stageDescription"
                        }
                    }
                }
                val task = runBlocking {
                    manager.enqueueMediaTaskJsonWithProgress(plan.requestJson, progressListener)
                }
                runOnUiThread {
                    updateSdkFfmpegVideoPreview(status, mode, task)
                    val playableSuffix = if (
                        task.status == co.mp.sdk.MediaTaskStatus.COMPLETED &&
                        !task.outputLocalPath.isNullOrBlank()
                    ) {
                        "\nPreview requested for ${File(task.outputLocalPath!!).name}"
                    } else {
                        ""
                    }
                    status.text = describeSdkFfmpegTask(mode, task) + playableSuffix
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "SDK FFmpeg $mode failed: ${t.message}"
                    Log.e(TAG, "Failed to run SDK FFmpeg $mode demo", t)
                }
            }
        }
            .apply { name = "mp-demo-sdk-ffmpeg-$mode" }
            .start()
    }

    private fun updateSdkFfmpegVideoPreview(status: TextView, mode: String, task: co.mp.sdk.MediaTask) {
        val outputPath = task.outputLocalPath
        if (task.status != co.mp.sdk.MediaTaskStatus.COMPLETED || outputPath.isNullOrBlank()) return
        val outputFile = File(outputPath)
        if (!outputFile.exists() || outputFile.length() <= 0L) {
            status.text = "SDK FFmpeg $mode completed but output is missing: $outputPath"
            return
        }
        if (outputFile.extension.equals("mp4", ignoreCase = true)) {
            showGeneratedVideoPreview(status, "SDK FFmpeg $mode", outputFile)
        } else {
            status.text = "SDK FFmpeg $mode output ready: ${outputFile.name}, ${outputFile.length()} bytes"
        }
    }

    private fun describeSdkFfmpegTask(mode: String, task: co.mp.sdk.MediaTask): String =
        when (task.status) {
            co.mp.sdk.MediaTaskStatus.COMPLETED ->
                "SDK FFmpeg $mode completed: output=${task.outputLocalPath ?: task.outputFileId}, result=${task.resultJson}"
            co.mp.sdk.MediaTaskStatus.FAILED ->
                "SDK FFmpeg $mode failed: ${task.error}"
            co.mp.sdk.MediaTaskStatus.CANCELLED ->
                "SDK FFmpeg $mode cancelled"
            else ->
                "SDK FFmpeg $mode ${task.status}: progress=${task.progress}"
        }

    /** Reuses the active SDK while keeping initialization off the UI thread. */
    private suspend fun ensureClient(): SdkClient = sdkSetupMutex.withLock {
        sdkClient ?: initializeClient(createDemoConfig(filesDir.absolutePath)).also { sdkClient = it }
    }

    /** Releases a client handle if asynchronous startup fails or is interrupted. */
    private suspend fun initializeClient(config: SdkConfig): SdkClient {
        val client = createClient(config)
        try {
            client.initialize()
            return client
        } catch (error: Throwable) {
            client.destroy()
            throw error
        }
    }

    private fun ensureMediaDemoFileManager(): FileManager {
        mediaDemoFileManager?.let { return it }
        val authManager = AuthManager("https://api.example.com")
        val fileClient = FileClient("https://api.example.com", authManager)
        val fileManager = runBlocking { FileManager.create(fileClient) }
        mediaDemoAuthManager = authManager
        mediaDemoFileClient = fileClient
        mediaDemoFileManager = fileManager
        return fileManager
    }

    /** Reuses one resource facade across concurrent demo requests. */
    private suspend fun ensureFileResourceFacade(): MpAndroidFileResourceFacade = fileResourceFacadeMutex.withLock {
        fileResourceFacade?.let { return@withLock it }
        MpAndroidFileResourceFacade.create(this, ensureMediaDemoFileManager()).also {
            fileResourceFacade = it
        }
    }

    private fun runFileResourcePrepareDemo(status: TextView) {
        status.text = "Preparing local SDK cache..."
        Thread {
            try {
                val file = writeDemoCacheFile("cache-first-demo.txt", "Android cache-first demo ${System.currentTimeMillis()}")
                val json = runBlocking {
                    ensureFileResourceFacade().prepareLocalFileFromUriJson(
                        uri = Uri.fromFile(file),
                        filename = file.name,
                        mimeType = "text/plain",
                    )
                }
                val fileId = requireJsonString(json, "file_id")
                demoPreparedFileId = fileId
                runOnUiThread {
                    status.text = "Cache ready\nfileId=$fileId\npath=${requireJsonString(json, "local_path")}"
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "Prepare cache failed: ${t.message}"
                    Log.e(TAG, "File resource prepare demo failed", t)
                }
            }
        }.apply { name = "mp-demo-file-prepare" }.start()
    }

    private fun runFileResourceUploadDemo(status: TextView) {
        status.text = "Preparing cache, then uploading..."
        Thread {
            try {
                val file = writeDemoCacheFile("upload-demo.txt", "Android upload demo ${System.currentTimeMillis()}")
                val json = runBlocking {
                    ensureFileResourceFacade().prepareAndUploadFileFromUriJson(
                        uri = Uri.fromFile(file),
                        filename = file.name,
                        mimeType = "text/plain",
                        uploadOptionsJson = JSONObject()
                            .put("cache_security_policy", "PlaintextCache")
                            .toString(),
                        progressListener = demoProgressListener(status, "file upload"),
                    )
                }
                val result = JSONObject(json)
                demoPreparedFileId = result.optString("local_file_id").ifBlank { null }
                demoUploadedServerFileId = result.optString("server_file_id").ifBlank { null }
                runOnUiThread {
                    status.text =
                        "Upload ready\nlocal=${demoPreparedFileId ?: "-"}\nserver=${demoUploadedServerFileId ?: "-"}"
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "Prepare + upload failed: ${t.message}"
                    Log.e(TAG, "File resource upload demo failed", t)
                }
            }
        }.apply { name = "mp-demo-file-upload" }.start()
    }

    private fun runFileResourceResolveDemo(status: TextView) {
        val fileId = demoUploadedServerFileId ?: demoPreparedFileId
        if (fileId.isNullOrBlank()) {
            status.text = "Prepare or upload a file first."
            return
        }
        status.text = "Resolving usable path for $fileId..."
        Thread {
            try {
                val json = runBlocking {
                    ensureFileResourceFacade().getOrPrepareFileJson(
                        fileId = fileId,
                        optionsJson = JSONObject()
                            .put("variant", JSONObject().put("kind", "original"))
                            .toString(),
                        progressListener = demoProgressListener(status, "resolve file"),
                    )
                }
                runOnUiThread {
                    status.text = "Usable path ready\nfileId=$fileId\npath=${requireJsonString(json, "local_path")}"
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "Get usable path failed: ${t.message}"
                    Log.e(TAG, "File resource resolve demo failed", t)
                }
            }
        }.apply { name = "mp-demo-file-resolve" }.start()
    }

    private fun runFileResourceVideoDemo(status: TextView) {
        status.text = "Uploading cover first, then video..."
        Thread {
            try {
                val coverFile = writeDemoCacheFile("demo-cover.jpg", "android cover ${System.currentTimeMillis()}")
                val videoFile = writeDemoCacheFile("demo-video.mp4", "android video ${System.currentTimeMillis()}")
                val json = runBlocking {
                    ensureFileResourceFacade().prepareAndUploadVideoWithCoverJson(
                        videoUri = Uri.fromFile(videoFile),
                        coverUri = Uri.fromFile(coverFile),
                        optionsJson = JSONObject()
                            .put(
                                "cover",
                                JSONObject()
                                    .put("cover_time_ms", 0)
                                    .put("cover_quality", 78)
                                    .put("cover_format", "jpg")
                                    .put("cover_source", "app"),
                            )
                            .put("transcode", JSONObject.NULL)
                            .toString(),
                        progressListener = demoProgressListener(status, "video upload"),
                    )
                }
                val result = JSONObject(json)
                val video = result.getJSONObject("video")
                val cover = result.getJSONObject("cover")
                demoVideoServerFileId = video.optString("server_file_id").ifBlank { null }
                demoUploadedServerFileId = demoVideoServerFileId
                runOnUiThread {
                    status.text =
                        "Video workflow ready\nvideo=${demoVideoServerFileId ?: "-"}\ncover=${cover.optString("server_file_id", "-")}"
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "Video + cover upload failed: ${t.message}"
                    Log.e(TAG, "File resource video demo failed", t)
                }
            }
        }.apply { name = "mp-demo-file-video" }.start()
    }

    private fun runFileResourceMediaDemo(status: TextView) {
        val fileId = demoVideoServerFileId ?: demoUploadedServerFileId ?: demoPreparedFileId
        if (fileId.isNullOrBlank()) {
            status.text = "Upload a video or file first."
            return
        }
        status.text = "Resolving media resource for $fileId..."
        Thread {
            try {
                val json = runBlocking {
                    ensureFileResourceFacade().getOrPrepareMediaJson(
                        fileId = fileId,
                        optionsJson = JSONObject()
                            .put("primary", JSONObject().put("kind", "original"))
                            .put("cover", JSONObject().put("quality", 78))
                            .toString(),
                        progressListener = demoProgressListener(status, "resolve media"),
                    )
                }
                val media = JSONObject(json)
                val primaryPath = media.optJSONObject("primary")?.optString("local_path", "-") ?: "-"
                val coverPath = media.optJSONObject("cover")?.optString("local_path", "missing") ?: "missing"
                runOnUiThread {
                    status.text = "Media ready\nprimary=$primaryPath\ncover=$coverPath"
                }
            } catch (t: Throwable) {
                runOnUiThread {
                    status.text = "Get media failed: ${t.message}"
                    Log.e(TAG, "File resource media demo failed", t)
                }
            }
        }.apply { name = "mp-demo-file-media" }.start()
    }

    private fun writeDemoCacheFile(filename: String, content: String): File {
        val file = File(cacheDir, filename)
        file.writeText(content)
        return file
    }

    private fun requireJsonString(json: String, key: String): String {
        val value = JSONObject(json).optString(key)
        require(value.isNotBlank()) { "Missing $key in JSON result" }
        return value
    }

    private fun demoProgressListener(status: TextView, label: String): ProgressListener =
        object : ProgressListener {
            override fun onProgress(current: ULong, total: ULong) {
                val percent = if (total == 0uL) 0uL else (current * 100uL) / total
                runOnUiThread {
                    status.text = "$label progress: $percent%"
                }
            }

            override fun onProgressWithSpeed(current: ULong, total: ULong, speedBytesPerSec: Double) {
                onProgress(current, total)
            }

            override fun onStageChanged(stageName: String, stageDescription: String) {
                runOnUiThread {
                    status.text = "$label stage: $stageName $stageDescription"
                }
            }

            override fun onError(errorMessage: String) {
                runOnUiThread {
                    status.text = "$label error: $errorMessage"
                }
            }

            override fun onCompleted() {
                runOnUiThread {
                    status.text = "$label completed; finalizing..."
                }
            }

            override fun onCancelled() {
                runOnUiThread {
                    status.text = "$label cancelled"
                }
            }
        }

    override fun onDestroy() {
        super.onDestroy()
        sdkScope.cancel()
        val client = sdkClient
        sdkClient = null
        CoroutineScope(Dispatchers.Main.immediate).launch {
            p2pDiscoveryMutex.withLock { closeP2pDiscoveryService() }
            p2pChatMutex.withLock { closeP2pChatClient() }
            if (client != null) {
                try {
                    client.shutdown()
                } catch (error: Exception) {
                    Log.w(TAG, "SDK shutdown failed", error)
                } finally {
                    client.destroy()
                }
            }
        }
        animationPreview?.playerController?.close()
        animationPreview = null
        webmEmojiPreview?.playerController?.close()
        webmEmojiPreview = null
        releaseGeneratedVideoPlayer()
        generatedVideoSurface?.release()
        generatedVideoSurface = null
        pendingGeneratedVideoFile = null
        pendingGeneratedVideoLabel = null
        generatedVideoStatusSink = null
        generatedVideoTextureView = null
        generatedVideoPosterView = null
        generatedVideoPreviewContainer = null
        try {
            nativeVideoCompressionHandle?.cancel()
            mediaDemoFileManager?.close()
            mediaDemoFileClient?.close()
            mediaDemoAuthManager?.close()
        } catch (_: Throwable) {
            // Best effort cleanup in example app.
        }
        mediaDemoFileManager = null
        mediaDemoFileClient = null
        mediaDemoAuthManager = null
    }
}
