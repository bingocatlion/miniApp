import 'package:flutter/material.dart' hide ConnectionState;
import 'package:flutter/services.dart';
import 'package:mp_sdk/mp_sdk.dart';
import 'dart:math';
import 'dart:async';

/// Extension to add description to ConnectionState
extension ConnectionStateExtension on ConnectionState {
  String get description {
    switch (this) {
      case ConnectionState.connected:
        return 'Connected';
      case ConnectionState.disconnected:
        return 'Disconnected';
      case ConnectionState.connecting:
        return 'Connecting';
      case ConnectionState.reconnecting:
        return 'Reconnecting';
    }
  }
}

/// Progress information for file operations
class ProgressInfo {
  final int current;
  final int total;

  const ProgressInfo(this.current, this.total);

  double get progress => total > 0 ? current / total : 0.0;
  String get percentage => '${(progress * 100).toStringAsFixed(1)}%';
  String get sizeInfo => '${_formatBytes(current)} / ${_formatBytes(total)}';

  static String _formatBytes(int bytes) {
    if (bytes < 1024) return '$bytes B';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
    if (bytes < 1024 * 1024 * 1024) {
      return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
    }
    return '${(bytes / (1024 * 1024 * 1024)).toStringAsFixed(1)} GB';
  }
}

/// Comprehensive Flutter example demonstrating Owl SDK usage
///
/// This example shows how to use the SDK in a Flutter application with:
/// - Authentication with UI feedback and form validation
/// - File upload/download with progress indicators and cancellation
/// - Real-time messaging with connection status and message history
/// - Error handling and user notifications
/// - Platform-specific optimizations and testing
class MpSdkFlutterExample extends StatefulWidget {
  const MpSdkFlutterExample({super.key});

  @override
  State<MpSdkFlutterExample> createState() =>
      _MpSdkFlutterExampleState();
}

class _MpSdkFlutterExampleState extends State<MpSdkFlutterExample>
    with TickerProviderStateMixin {
  SdkClient? _sdkClient;
  bool _isInitialized = false;
  bool _isLoading = false;
  String _status = 'Not initialized';

  // Animation controllers
  late AnimationController _statusAnimationController;
  late AnimationController _progressAnimationController;

  // Authentication state
  bool _isAuthenticated = false;
  String? _currentToken;
  final TextEditingController _usernameController =
      TextEditingController(text: 'demo_user');
  final TextEditingController _passwordController =
      TextEditingController(text: 'demo_password');
  final GlobalKey<FormState> _authFormKey = GlobalKey<FormState>();

  // File operation state
  ProgressInfo _uploadProgress = const ProgressInfo(0, 0);
  ProgressInfo _downloadProgress = const ProgressInfo(0, 0);
  String? _lastUploadedFileId;
  bool _isUploading = false;
  bool _isDownloading = false;

  // Messaging state
  ConnectionState _connectionState = ConnectionState.disconnected;
  final List<Message> _messages = [];
  final TextEditingController _messageController = TextEditingController();
  final TextEditingController _recipientController =
      TextEditingController(text: 'demo_recipient');
  final ScrollController _messageScrollController = ScrollController();
  StreamSubscription<Message>? _messageSubscription;
  StreamSubscription<ConnectionState>? _connectionSubscription;
  StreamSubscription<SdkUpdateEvent>? _updatesSubscription;
  final List<SdkRecoveryEvent> _recoveryEvents = [];

  // UI state
  final List<String> _logMessages = [];
  final ScrollController _logScrollController = ScrollController();

  @override
  void initState() {
    super.initState();
    _statusAnimationController = AnimationController(
      duration: const Duration(milliseconds: 300),
      vsync: this,
    );
    _progressAnimationController = AnimationController(
      duration: const Duration(milliseconds: 500),
      vsync: this,
    );
    _initializeSDK();
  }

  @override
  void dispose() {
    _statusAnimationController.dispose();
    _progressAnimationController.dispose();
    _messageSubscription?.cancel();
    _connectionSubscription?.cancel();
    _updatesSubscription?.cancel();
    _sdkClient?.shutdown();
    _sdkClient?.dispose();
    _usernameController.dispose();
    _passwordController.dispose();
    _messageController.dispose();
    _recipientController.dispose();
    _messageScrollController.dispose();
    _logScrollController.dispose();
    super.dispose();
  }

  Future<void> _initializeSDK() async {
    setState(() {
      _isLoading = true;
      _status = 'Initializing SDK...';
    });
    _addLogMessage('🚀 Starting SDK initialization...');

    try {
      // Create optimized configuration based on platform
      final config = _createOptimizedConfig();
      _addLogMessage('📋 Created SDK configuration: ${config.toString()}');

      _sdkClient = SdkClient(config);
      await _sdkClient!.initialize();

      // Set up authentication state monitoring
      _setupAuthenticationMonitoring();

      // Set up messaging listeners
      _setupMessagingListeners();

      // Set up Updates recovery listener
      await _setupUpdateRecoveryListeners();

      setState(() {
        _isInitialized = true;
        _isLoading = false;
        _status = 'SDK initialized successfully';
      });

      _addLogMessage('✅ SDK initialized successfully');
      _statusAnimationController.forward();

      // Check initial authentication state
      await _checkAuthenticationState();
    } catch (e, stackTrace) {
      setState(() {
        _isLoading = false;
        _status = 'Failed to initialize SDK: $e';
      });
      _addLogMessage('❌ SDK initialization failed: $e');
      _addLogMessage('Stack trace: $stackTrace');

      // Show error dialog
      if (mounted) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) {
            _showErrorDialog('SDK Initialization Failed', e.toString());
          }
        });
      }
    }
  }

  SdkConfig _createOptimizedConfig() {
    // Platform-specific optimizations
    int cacheSize = 50 * 1024 * 1024; // Default 50MB
    int chunkSize = 512 * 1024; // Default 512KB

    // Adjust based on platform capabilities
    // Note: In a real app, you might query device capabilities
    if (Theme.of(context).platform == TargetPlatform.android ||
        Theme.of(context).platform == TargetPlatform.iOS) {
      // Mobile optimizations
      cacheSize = 30 * 1024 * 1024; // 30MB for mobile
      chunkSize = 256 * 1024; // 256KB chunks for mobile
    } else {
      // Desktop optimizations
      cacheSize = 100 * 1024 * 1024; // 100MB for desktop
      chunkSize = 1024 * 1024; // 1MB chunks for desktop
    }

    return SdkConfig(
      apiEndpoint: 'https://api.example.com',
      storagePath: null, // Use default platform-specific path
      cacheSizeLimit: cacheSize,
      chunkSize: chunkSize,
      enableAutoRetry: true,
    );
  }

  void _setupAuthenticationMonitoring() {
    // Note: In the current implementation, we don't have auth state streams
    // This would be implemented when the native library supports it
    _addLogMessage('🔐 Authentication monitoring set up');
  }

  void _setupMessagingListeners() {
    if (_sdkClient?.messagingClient != null) {
      // Set up message stream subscription
      _messageSubscription = _sdkClient!.messagingClient.messageStream.listen(
        (message) {
          setState(() {
            _messages.insert(0, message);
          });
          _addLogMessage('📨 Received message: ${message.content}');
          _scrollToBottomOfMessages();
        },
        onError: (error) {
          _addLogMessage('❌ Message stream error: $error');
        },
      );

      // Set up connection state stream subscription
      _connectionSubscription =
          _sdkClient!.messagingClient.connectionStateStream.listen(
        (state) {
          setState(() {
            _connectionState = state;
          });
          _addLogMessage('🔗 Connection state changed: ${state.name}');
        },
        onError: (error) {
          _addLogMessage('❌ Connection state stream error: $error');
        },
      );

      _addLogMessage('📡 Messaging listeners set up');
    }
  }

  Future<void> _setupUpdateRecoveryListeners() async {
    final client = _sdkClient;
    if (client == null) {
      return;
    }

    // The native listener activates the FFI callback; the app consumes the
    // broadcast stream so UI code has one event path.
    await client.setUpdateListener((_) {});
    _updatesSubscription = client.updatesStream.listen(
      _handleSdkUpdateEvent,
      onError: (error) {
        _addLogMessage('Updates stream error: $error');
      },
    );
    _addLogMessage('Updates recovery listener set up');
  }

  @visibleForTesting
  void simulateRecoveryEventForTest(SdkUpdateEvent event) {
    _handleSdkUpdateEvent(event);
  }

  @visibleForTesting
  bool validateAuthFormForTest() {
    return _authFormKey.currentState!.validate();
  }

  void _handleSdkUpdateEvent(SdkUpdateEvent event) {
    final recoveryEvent = event.decodeRecoveryEvent();
    if (recoveryEvent == null) {
      return;
    }

    setState(() {
      _recoveryEvents.insert(0, recoveryEvent);
    });
    _addLogMessage(_recoveryLogMessage(recoveryEvent));
  }

  void _simulateHistoryInvalidatedRecoveryEvent() {
    simulateRecoveryEventForTest(
      const SdkUpdateEvent(
        kind: SdkUpdateEvent.kindHistoryInvalidated,
        payloadJson:
            '{"kind":"history_invalidated","peer_type":1,"peer_id":9001,"min_id":10,"max_id":99,"reason":"demo_rebuild"}',
      ),
    );
  }

  String _recoveryLogMessage(SdkRecoveryEvent event) {
    if (event is SdkHistoryInvalidatedEvent) {
      return 'Recovery event: history invalidated peer=${event.peerId} reason=${event.reason}';
    }
    if (event is SdkEncryptedSessionGapEvent) {
      return 'Recovery event: encrypted session gap chat=${event.chatId} qts=${event.fromQts}-${event.toQts} reason=${event.reason}';
    }
    return 'Recovery event: ${event.kind} reason=${event.reason}';
  }

  Future<void> _checkAuthenticationState() async {
    if (_sdkClient?.authManager != null) {
      try {
        final isAuth = await _sdkClient!.authManager.isAuthenticated();
        final token = await _sdkClient!.authManager.getToken();

        setState(() {
          _isAuthenticated = isAuth;
          _currentToken = token;
        });

        _addLogMessage(
            '🔍 Authentication check: ${isAuth ? "authenticated" : "not authenticated"}');
      } catch (e) {
        _addLogMessage('❌ Authentication check failed: $e');
      }
    }
  }

  Future<void> _login() async {
    if (_sdkClient == null || !_authFormKey.currentState!.validate()) return;

    setState(() {
      _isLoading = true;
      _status = 'Logging in...';
    });

    _addLogMessage('🔑 Attempting login for user: ${_usernameController.text}');

    try {
      await _sdkClient!.authManager.login(
        _usernameController.text.trim(),
        _passwordController.text,
      );

      // Get updated authentication state
      final isAuth = await _sdkClient!.authManager.isAuthenticated();
      final token = await _sdkClient!.authManager.getToken();

      setState(() {
        _isAuthenticated = isAuth;
        _currentToken = token;
        _isLoading = false;
        _status = 'Login successful';
      });

      _addLogMessage('✅ Login successful');
      _showSuccessSnackBar('Login successful!');

      // Clear password for security
      _passwordController.clear();
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Login failed: $e';
      });

      _addLogMessage('❌ Login failed: $e');
      _showErrorDialog('Login Failed', e.toString());
    }
  }

  Future<void> _logout() async {
    if (_sdkClient == null) return;

    setState(() {
      _isLoading = true;
      _status = 'Logging out...';
    });

    _addLogMessage('🚪 Logging out...');

    try {
      await _sdkClient!.authManager.logout();

      setState(() {
        _isAuthenticated = false;
        _currentToken = null;
        _isLoading = false;
        _status = 'Logged out successfully';
      });

      _addLogMessage('✅ Logout successful');
      _showSuccessSnackBar('Logged out successfully!');

      // Disconnect messaging if connected
      if (_connectionState == ConnectionState.connected) {
        await _disconnectMessaging();
      }
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Logout failed: $e';
      });

      _addLogMessage('❌ Logout failed: $e');
      _showErrorDialog('Logout Failed', e.toString());
    }
  }

  Future<void> _refreshToken() async {
    if (_sdkClient == null || !_isAuthenticated) return;

    setState(() {
      _isLoading = true;
      _status = 'Refreshing token...';
    });

    _addLogMessage('🔄 Refreshing authentication token...');

    try {
      await _sdkClient!.authManager.refreshToken();

      final token = await _sdkClient!.authManager.getToken();

      setState(() {
        _currentToken = token;
        _isLoading = false;
        _status = 'Token refreshed successfully';
      });

      _addLogMessage('✅ Token refresh successful');
      _showSuccessSnackBar('Token refreshed!');
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Token refresh failed: $e';
      });

      _addLogMessage('❌ Token refresh failed: $e');
      _showErrorDialog('Token Refresh Failed', e.toString());
    }
  }

  Future<void> _uploadTestFile() async {
    if (_sdkClient == null) return;

    setState(() {
      _isUploading = true;
      _isLoading = true;
      _status = 'Uploading test file...';
      _uploadProgress = const ProgressInfo(0, 0);
    });

    _addLogMessage('📤 Starting file upload...');

    try {
      // Create test file data with random content
      final random = Random();
      final fileSize = 1024 * 1024; // 1MB
      final testData = Uint8List.fromList(
          List.generate(fileSize, (i) => random.nextInt(256)));

      final filename =
          'flutter_test_file_${DateTime.now().millisecondsSinceEpoch}.bin';
      _addLogMessage(
          '📁 Created test file: $filename (${ProgressInfo._formatBytes(fileSize)})');

      // Simulate progress updates (since the current implementation doesn't support real progress)
      _simulateProgress(fileSize, (progress) {
        setState(() {
          _uploadProgress = progress;
        });
      });

      final fileId = await _sdkClient!.fileManager.uploadLargeFile(
        testData,
        filename,
      );

      setState(() {
        _lastUploadedFileId = fileId;
        _isUploading = false;
        _isLoading = false;
        _status = 'File uploaded successfully: $fileId';
        _uploadProgress = ProgressInfo(fileSize, fileSize);
      });

      _addLogMessage('✅ File uploaded successfully: $fileId');
      _showSuccessSnackBar('File uploaded successfully!');
    } catch (e) {
      setState(() {
        _isUploading = false;
        _isLoading = false;
        _status = 'Upload failed: $e';
        _uploadProgress = const ProgressInfo(0, 0);
      });

      _addLogMessage('❌ Upload failed: $e');
      _showErrorDialog('Upload Failed', e.toString());
    }
  }

  Future<void> _downloadFile() async {
    if (_sdkClient == null || _lastUploadedFileId == null) return;

    setState(() {
      _isDownloading = true;
      _isLoading = true;
      _status = 'Downloading file...';
      _downloadProgress = const ProgressInfo(0, 0);
    });

    _addLogMessage('📥 Starting file download: $_lastUploadedFileId');

    try {
      // Simulate progress updates
      _simulateProgress(1024 * 1024, (progress) {
        setState(() {
          _downloadProgress = progress;
        });
      });

      final data =
          await _sdkClient!.fileManager.downloadFile(_lastUploadedFileId!);

      setState(() {
        _isDownloading = false;
        _isLoading = false;
        _status =
            'File downloaded successfully: ${ProgressInfo._formatBytes(data.length)}';
        _downloadProgress = ProgressInfo(data.length, data.length);
      });

      _addLogMessage(
          '✅ File downloaded successfully: ${ProgressInfo._formatBytes(data.length)}');
      _showSuccessSnackBar('File downloaded successfully!');

      // Verify data integrity (simple check)
      if (data.isNotEmpty) {
        _addLogMessage(
            '🔍 Data integrity check: ${data.length} bytes received');
      }
    } catch (e) {
      setState(() {
        _isDownloading = false;
        _isLoading = false;
        _status = 'Download failed: $e';
        _downloadProgress = const ProgressInfo(0, 0);
      });

      _addLogMessage('❌ Download failed: $e');
      _showErrorDialog('Download Failed', e.toString());
    }
  }

  Future<void> _clearFileCache() async {
    if (_sdkClient == null) return;

    setState(() {
      _isLoading = true;
      _status = 'Clearing file cache...';
    });

    _addLogMessage('🧹 Clearing file cache...');

    try {
      final cacheSizeBefore = await _sdkClient!.fileManager.getCacheSize();
      await _sdkClient!.fileManager.clearCache();
      final cacheSizeAfter = await _sdkClient!.fileManager.getCacheSize();

      setState(() {
        _isLoading = false;
        _status = 'Cache cleared successfully';
      });

      _addLogMessage(
          '✅ Cache cleared: ${ProgressInfo._formatBytes(cacheSizeBefore)} → ${ProgressInfo._formatBytes(cacheSizeAfter)}');
      _showSuccessSnackBar('Cache cleared successfully!');
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Cache clear failed: $e';
      });

      _addLogMessage('❌ Cache clear failed: $e');
      _showErrorDialog('Cache Clear Failed', e.toString());
    }
  }

  void _simulateProgress(int totalSize, Function(ProgressInfo) onProgress) {
    // Simulate realistic progress updates
    Timer.periodic(const Duration(milliseconds: 100), (timer) {
      if (!mounted) {
        timer.cancel();
        return;
      }

      final elapsed = timer.tick * 100;
      final progress =
          (elapsed / 2000.0).clamp(0.0, 1.0); // 2 second simulation
      final current = (totalSize * progress).round();

      onProgress(ProgressInfo(current, totalSize));

      if (progress >= 1.0) {
        timer.cancel();
      }
    });
  }

  Future<void> _connectMessaging() async {
    if (_sdkClient == null) return;

    setState(() {
      _isLoading = true;
      _status = 'Connecting to messaging...';
    });

    _addLogMessage('🔗 Connecting to messaging service...');

    try {
      await _sdkClient!.messagingClient.connect();
      setState(() {
        _isLoading = false;
        _status = 'Connected to messaging service';
      });

      _addLogMessage('✅ Connected to messaging service');
      _showSuccessSnackBar('Connected to messaging!');
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Connection failed: $e';
      });

      _addLogMessage('❌ Messaging connection failed: $e');
      _showErrorDialog('Connection Failed', e.toString());
    }
  }

  Future<void> _disconnectMessaging() async {
    if (_sdkClient == null) return;

    _addLogMessage('🔌 Disconnecting from messaging service...');

    try {
      await _sdkClient!.messagingClient.disconnect();
      setState(() {
        _status = 'Disconnected from messaging service';
      });

      _addLogMessage('✅ Disconnected from messaging service');
      _showSuccessSnackBar('Disconnected from messaging');
    } catch (e) {
      _addLogMessage('❌ Messaging disconnection failed: $e');
      _showErrorDialog('Disconnection Failed', e.toString());
    }
  }

  Future<void> _sendMessage() async {
    if (_sdkClient == null || _messageController.text.trim().isEmpty) return;

    final content = _messageController.text.trim();
    final recipient = _recipientController.text.trim().isEmpty
        ? 'default_recipient'
        : _recipientController.text.trim();

    _addLogMessage('📤 Sending message to $recipient: $content');

    try {
      await _sdkClient!.messagingClient.sendMessage(content, recipient);

      // Create local message for immediate UI feedback
      final localMessage = Message(
        id: 'local_${DateTime.now().millisecondsSinceEpoch}',
        content: content,
        sender: 'You',
        recipient: recipient,
        timestamp: DateTime.now(),
      );

      setState(() {
        _messages.insert(0, localMessage);
        _status = 'Message sent successfully';
      });

      _messageController.clear();
      _addLogMessage('✅ Message sent successfully');
      _showSuccessSnackBar('Message sent!');
      _scrollToBottomOfMessages();
    } catch (e) {
      setState(() {
        _status = 'Failed to send message: $e';
      });

      _addLogMessage('❌ Failed to send message: $e');
      _showErrorDialog('Send Message Failed', e.toString());
    }
  }

  Future<void> _loadMessageHistory() async {
    if (_sdkClient == null) return;
    final peerUserId = _recipientController.text.trim();
    if (peerUserId.isEmpty) {
      _showErrorDialog('Load History Failed', 'Recipient user id is required');
      return;
    }

    setState(() {
      _isLoading = true;
      _status = 'Loading private history for $peerUserId...';
    });

    _addLogMessage('📜 Loading private history for $peerUserId...');

    try {
      final history = await _sdkClient!.messagingClient.getUserMessageHistory(
        userId: peerUserId,
        limit: 50,
      );

      setState(() {
        _messages.clear();
        _messages.addAll(history);
        _isLoading = false;
        _status =
            'Private history loaded for $peerUserId: ${history.length} messages';
      });

      _addLogMessage(
          '✅ Loaded ${history.length} private messages for $peerUserId');
      _showSuccessSnackBar('Private history loaded!');
    } catch (e) {
      setState(() {
        _isLoading = false;
        _status = 'Failed to load message history: $e';
      });

      _addLogMessage('❌ Failed to load message history: $e');
      _showErrorDialog('Load History Failed', e.toString());
    }
  }

  void _clearMessageHistory() {
    setState(() {
      _messages.clear();
    });

    _sdkClient?.messagingClient.clearMessageHistory();
    _addLogMessage('🧹 Message history cleared');
    _showSuccessSnackBar('Message history cleared!');
  }

  void _simulateReceiveMessage() {
    final messages = [
      'Hello from the server!',
      'This is a test message',
      'How are you doing?',
      'The SDK is working great!',
      'Real-time messaging is awesome!',
    ];

    final randomMessage = messages[Random().nextInt(messages.length)];
    final simulatedMessage = Message(
      id: 'sim_${DateTime.now().millisecondsSinceEpoch}',
      content: randomMessage,
      sender: 'TestBot',
      recipient: 'You',
      timestamp: DateTime.now(),
    );

    _sdkClient?.messagingClient.simulateReceiveMessage(simulatedMessage);
    _addLogMessage('🤖 Simulated incoming message: $randomMessage');
  }

  // Utility methods
  void _addLogMessage(String message) {
    final timestamp = DateTime.now().toIso8601String().substring(11, 19);
    setState(() {
      _logMessages.insert(0, '[$timestamp] $message');
      // Keep only last 100 log messages
      if (_logMessages.length > 100) {
        _logMessages.removeRange(100, _logMessages.length);
      }
    });
  }

  void _scrollToBottomOfMessages() {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_messageScrollController.hasClients) {
        _messageScrollController.animateTo(
          0.0,
          duration: const Duration(milliseconds: 300),
          curve: Curves.easeOut,
        );
      }
    });
  }

  void _showSuccessSnackBar(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Row(
          children: [
            const Icon(Icons.check_circle, color: Colors.white),
            const SizedBox(width: 8),
            Expanded(child: Text(message)),
          ],
        ),
        backgroundColor: Colors.green,
        duration: const Duration(seconds: 2),
      ),
    );
  }

  void _showErrorDialog(String title, String message) {
    if (!mounted) return;
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        title: Row(
          children: [
            const Icon(Icons.error, color: Colors.red),
            const SizedBox(width: 8),
            Text(title),
          ],
        ),
        content: SingleChildScrollView(
          child: Text(message),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.of(context).pop(),
            child: const Text('OK'),
          ),
        ],
      ),
    );
  }

  String? _validateUsername(String? value) {
    if (value == null || value.trim().isEmpty) {
      return 'Username is required';
    }
    if (value.trim().length < 3) {
      return 'Username must be at least 3 characters';
    }
    return null;
  }

  String? _validatePassword(String? value) {
    if (value == null || value.isEmpty) {
      return 'Password is required';
    }
    if (value.length < 6) {
      return 'Password must be at least 6 characters';
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Owl SDK Flutter Example'),
        backgroundColor: Theme.of(context).colorScheme.inversePrimary,
        actions: [
          IconButton(
            icon: const Icon(Icons.refresh),
            onPressed:
                _isInitialized && !_isLoading ? () => _initializeSDK() : null,
            tooltip: 'Reinitialize SDK',
          ),
        ],
      ),
      body: Column(
        children: [
          // Status bar
          Container(
            width: double.infinity,
            padding: const EdgeInsets.all(12.0),
            color: _isInitialized
                ? Colors.green.withValues(alpha: 0.1)
                : Colors.orange.withValues(alpha: 0.1),
            child: Row(
              children: [
                Icon(
                  _isInitialized ? Icons.check_circle : Icons.warning,
                  color: _isInitialized ? Colors.green : Colors.orange,
                  size: 20,
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    _status,
                    style: TextStyle(
                      color: _isInitialized
                          ? Colors.green[800]
                          : Colors.orange[800],
                      fontWeight: FontWeight.w500,
                    ),
                  ),
                ),
                if (_isLoading) ...[
                  const SizedBox(width: 8),
                  const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  ),
                ],
              ],
            ),
          ),

          // Tab navigation
          Expanded(
            child: DefaultTabController(
              length: 4,
              child: Column(
                children: [
                  const TabBar(
                    tabs: [
                      Tab(icon: Icon(Icons.info), text: 'Status'),
                      Tab(icon: Icon(Icons.security), text: 'Auth'),
                      Tab(icon: Icon(Icons.file_copy), text: 'Files'),
                      Tab(icon: Icon(Icons.message), text: 'Messages'),
                    ],
                  ),
                  Expanded(
                    child: TabBarView(
                      children: [
                        _buildStatusTab(),
                        _buildAuthenticationTab(),
                        _buildFileOperationsTab(),
                        _buildMessagingTab(),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildStatusTab() {
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16.0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // SDK Information Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'SDK Information',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 16),
                  _buildInfoRow('Status',
                      _isInitialized ? 'Initialized' : 'Not Initialized'),
                  FutureBuilder<String>(
                    future: _sdkClient?.getVersion().then(
                              (value) => value ?? 'Not available',
                            ) ??
                        Future.value('Not available'),
                    builder: (context, snapshot) {
                      return _buildInfoRow(
                          'Version', snapshot.data ?? 'Loading...');
                    },
                  ),
                  _buildInfoRow('Ready', '${_sdkClient?.isReady ?? false}'),
                  _buildInfoRow('Platform', Theme.of(context).platform.name),
                  const SizedBox(height: 16),
                  if (!_isInitialized)
                    ElevatedButton.icon(
                      onPressed: _isLoading ? null : _initializeSDK,
                      icon: const Icon(Icons.play_arrow),
                      label: const Text('Initialize SDK'),
                    ),
                ],
              ),
            ),
          ),

          const SizedBox(height: 16),

          // Recovery Events Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Recovery Events',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 8),
                  if (_recoveryEvents.isEmpty)
                    const Text('No recovery events')
                  else
                    ..._recoveryEvents.take(3).map(
                          (event) => Padding(
                            padding: const EdgeInsets.symmetric(vertical: 4.0),
                            child: Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                const Icon(Icons.sync_problem, size: 18),
                                const SizedBox(width: 8),
                                Expanded(
                                    child: Text(_recoveryLogMessage(event))),
                              ],
                            ),
                          ),
                        ),
                  const SizedBox(height: 12),
                  OutlinedButton.icon(
                    onPressed: _simulateHistoryInvalidatedRecoveryEvent,
                    icon: const Icon(Icons.sync),
                    label: const Text('Simulate Recovery Event'),
                  ),
                ],
              ),
            ),
          ),

          const SizedBox(height: 16),

          // Activity Log Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    mainAxisAlignment: MainAxisAlignment.spaceBetween,
                    children: [
                      Text(
                        'Activity Log',
                        style: Theme.of(context).textTheme.headlineSmall,
                      ),
                      TextButton.icon(
                        onPressed: () {
                          setState(() {
                            _logMessages.clear();
                          });
                        },
                        icon: const Icon(Icons.clear),
                        label: const Text('Clear'),
                      ),
                    ],
                  ),
                  const SizedBox(height: 8),
                  Container(
                    height: 300,
                    decoration: BoxDecoration(
                      border: Border.all(color: Colors.grey.shade300),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: _logMessages.isEmpty
                        ? const Center(child: Text('No activity yet'))
                        : ListView.builder(
                            controller: _logScrollController,
                            itemCount: _logMessages.length,
                            itemBuilder: (context, index) {
                              final message = _logMessages[index];
                              return Padding(
                                padding: const EdgeInsets.symmetric(
                                  horizontal: 8.0,
                                  vertical: 2.0,
                                ),
                                child: Text(
                                  message,
                                  style: const TextStyle(
                                    fontFamily: 'monospace',
                                    fontSize: 12,
                                  ),
                                ),
                              );
                            },
                          ),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildInfoRow(String label, String value) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4.0),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: 80,
            child: Text(
              '$label:',
              style: const TextStyle(fontWeight: FontWeight.w500),
            ),
          ),
          Expanded(child: Text(value)),
        ],
      ),
    );
  }

  Widget _buildAuthenticationTab() {
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16.0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Authentication Status Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Authentication Status',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 16),
                  Row(
                    children: [
                      Icon(
                        _isAuthenticated ? Icons.check_circle : Icons.cancel,
                        color: _isAuthenticated ? Colors.green : Colors.red,
                      ),
                      const SizedBox(width: 8),
                      Text(
                        _isAuthenticated
                            ? 'Authenticated'
                            : 'Not Authenticated',
                        style: TextStyle(
                          color: _isAuthenticated ? Colors.green : Colors.red,
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ],
                  ),
                  if (_currentToken != null) ...[
                    const SizedBox(height: 8),
                    Text(
                        'Token: ${_currentToken!.length > 20 ? "${_currentToken!.substring(0, 20)}..." : _currentToken}'),
                  ],
                ],
              ),
            ),
          ),

          const SizedBox(height: 16),

          // Login Form Card
          if (!_isAuthenticated) ...[
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Form(
                  key: _authFormKey,
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Login',
                        style: Theme.of(context).textTheme.headlineSmall,
                      ),
                      const SizedBox(height: 16),
                      TextFormField(
                        controller: _usernameController,
                        decoration: const InputDecoration(
                          labelText: 'Username',
                          border: OutlineInputBorder(),
                          prefixIcon: Icon(Icons.person),
                        ),
                        validator: _validateUsername,
                        enabled: !_isLoading,
                      ),
                      const SizedBox(height: 16),
                      TextFormField(
                        controller: _passwordController,
                        decoration: const InputDecoration(
                          labelText: 'Password',
                          border: OutlineInputBorder(),
                          prefixIcon: Icon(Icons.lock),
                        ),
                        obscureText: true,
                        validator: _validatePassword,
                        enabled: !_isLoading,
                        onFieldSubmitted: (_) => _login(),
                      ),
                      const SizedBox(height: 16),
                      SizedBox(
                        width: double.infinity,
                        child: ElevatedButton.icon(
                          onPressed:
                              _isInitialized && !_isLoading ? _login : null,
                          icon: const Icon(Icons.login),
                          label: const Text('Login'),
                        ),
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ] else ...[
            // Authenticated Actions Card
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Account Actions',
                      style: Theme.of(context).textTheme.headlineSmall,
                    ),
                    const SizedBox(height: 16),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        ElevatedButton.icon(
                          onPressed: _isLoading ? null : _refreshToken,
                          icon: const Icon(Icons.refresh),
                          label: const Text('Refresh Token'),
                        ),
                        ElevatedButton.icon(
                          onPressed: _isLoading ? null : _logout,
                          icon: const Icon(Icons.logout),
                          label: const Text('Logout'),
                          style: ElevatedButton.styleFrom(
                            backgroundColor: Colors.red,
                            foregroundColor: Colors.white,
                          ),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildFileOperationsTab() {
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16.0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // File Operations Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'File Operations',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 16),

                  // Upload Section
                  Text(
                    'Upload',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  if (_uploadProgress.total > 0) ...[
                    LinearProgressIndicator(value: _uploadProgress.progress),
                    const SizedBox(height: 4),
                    Text(
                        '${_uploadProgress.percentage} - ${_uploadProgress.sizeInfo}'),
                    const SizedBox(height: 8),
                  ],
                  ElevatedButton.icon(
                    onPressed: _isInitialized && !_isUploading && !_isLoading
                        ? _uploadTestFile
                        : null,
                    icon: _isUploading
                        ? const SizedBox(
                            width: 16,
                            height: 16,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Icon(Icons.upload),
                    label: Text(_isUploading
                        ? 'Uploading...'
                        : 'Upload Test File (1MB)'),
                  ),

                  const SizedBox(height: 24),

                  // Download Section
                  Text(
                    'Download',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  if (_lastUploadedFileId != null) ...[
                    Text('Last uploaded: $_lastUploadedFileId'),
                    const SizedBox(height: 8),
                  ],
                  if (_downloadProgress.total > 0) ...[
                    LinearProgressIndicator(value: _downloadProgress.progress),
                    const SizedBox(height: 4),
                    Text(
                        '${_downloadProgress.percentage} - ${_downloadProgress.sizeInfo}'),
                    const SizedBox(height: 8),
                  ],
                  ElevatedButton.icon(
                    onPressed: _isInitialized &&
                            _lastUploadedFileId != null &&
                            !_isDownloading &&
                            !_isLoading
                        ? _downloadFile
                        : null,
                    icon: _isDownloading
                        ? const SizedBox(
                            width: 16,
                            height: 16,
                            child: CircularProgressIndicator(strokeWidth: 2),
                          )
                        : const Icon(Icons.download),
                    label: Text(
                        _isDownloading ? 'Downloading...' : 'Download File'),
                  ),

                  const SizedBox(height: 24),

                  // Cache Management
                  Text(
                    'Cache Management',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const SizedBox(height: 8),
                  ElevatedButton.icon(
                    onPressed:
                        _isInitialized && !_isLoading ? _clearFileCache : null,
                    icon: const Icon(Icons.clear_all),
                    label: const Text('Clear Cache'),
                    style: ElevatedButton.styleFrom(
                      backgroundColor: Colors.orange,
                      foregroundColor: Colors.white,
                    ),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildMessagingTab() {
    return SingleChildScrollView(
      padding: const EdgeInsets.all(16.0),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          // Connection Status Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Messaging Connection',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 16),
                  Row(
                    children: [
                      Icon(
                        _getConnectionIcon(),
                        color: _getConnectionColor(),
                      ),
                      const SizedBox(width: 8),
                      Text(
                        _connectionState.name.toUpperCase(),
                        style: TextStyle(
                          color: _getConnectionColor(),
                          fontWeight: FontWeight.w500,
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 16),
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    children: [
                      ElevatedButton.icon(
                        onPressed: _isInitialized &&
                                _connectionState ==
                                    ConnectionState.disconnected &&
                                !_isLoading
                            ? _connectMessaging
                            : null,
                        icon: const Icon(Icons.connect_without_contact),
                        label: const Text('Connect'),
                      ),
                      ElevatedButton.icon(
                        onPressed: _isInitialized &&
                                _connectionState == ConnectionState.connected &&
                                !_isLoading
                            ? _disconnectMessaging
                            : null,
                        icon: const Icon(Icons.link_off),
                        label: const Text('Disconnect'),
                        style: ElevatedButton.styleFrom(
                          backgroundColor: Colors.red,
                          foregroundColor: Colors.white,
                        ),
                      ),
                      ElevatedButton.icon(
                        onPressed: _isInitialized ? _loadMessageHistory : null,
                        icon: const Icon(Icons.history),
                        label: const Text('Load User History'),
                      ),
                      ElevatedButton.icon(
                        onPressed:
                            _messages.isNotEmpty ? _clearMessageHistory : null,
                        icon: const Icon(Icons.clear_all),
                        label: const Text('Clear'),
                      ),
                    ],
                  ),
                ],
              ),
            ),
          ),

          const SizedBox(height: 16),

          // Message Input Card
          if (_connectionState == ConnectionState.connected) ...[
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      'Send Message',
                      style: Theme.of(context).textTheme.headlineSmall,
                    ),
                    const SizedBox(height: 16),
                    TextField(
                      controller: _recipientController,
                      decoration: const InputDecoration(
                        labelText: 'Recipient',
                        helperText: 'Used as the private history peer id',
                        border: OutlineInputBorder(),
                        prefixIcon: Icon(Icons.person),
                      ),
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        Expanded(
                          child: TextField(
                            controller: _messageController,
                            decoration: const InputDecoration(
                              labelText: 'Message',
                              border: OutlineInputBorder(),
                              prefixIcon: Icon(Icons.message),
                            ),
                            onSubmitted: (_) => _sendMessage(),
                            maxLines: 2,
                          ),
                        ),
                        const SizedBox(width: 8),
                        Column(
                          children: [
                            ElevatedButton.icon(
                              onPressed: () {
                                if (_messageController.text.trim().isNotEmpty) {
                                  _sendMessage();
                                }
                              },
                              icon: const Icon(Icons.send),
                              label: const Text('Send'),
                            ),
                            const SizedBox(height: 4),
                            ElevatedButton.icon(
                              onPressed: _simulateReceiveMessage,
                              icon: const Icon(Icons.smart_toy),
                              label: const Text('Simulate'),
                              style: ElevatedButton.styleFrom(
                                backgroundColor: Colors.purple,
                                foregroundColor: Colors.white,
                              ),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(height: 16),
          ],

          // Message History Card
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16.0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Messages (${_messages.length})',
                    style: Theme.of(context).textTheme.headlineSmall,
                  ),
                  const SizedBox(height: 16),
                  Container(
                    height: 300,
                    decoration: BoxDecoration(
                      border: Border.all(color: Colors.grey.shade300),
                      borderRadius: BorderRadius.circular(8),
                    ),
                    child: _messages.isEmpty
                        ? const Center(child: Text('No messages yet'))
                        : ListView.builder(
                            controller: _messageScrollController,
                            itemCount: _messages.length,
                            itemBuilder: (context, index) {
                              final message = _messages[index];
                              final isFromUser = message.sender == 'You';

                              return Container(
                                margin: const EdgeInsets.symmetric(
                                  horizontal: 8.0,
                                  vertical: 4.0,
                                ),
                                child: Align(
                                  alignment: isFromUser
                                      ? Alignment.centerRight
                                      : Alignment.centerLeft,
                                  child: Container(
                                    constraints:
                                        const BoxConstraints(maxWidth: 250),
                                    padding: const EdgeInsets.all(12.0),
                                    decoration: BoxDecoration(
                                      color: isFromUser
                                          ? Colors.blue.shade100
                                          : Colors.grey.shade100,
                                      borderRadius: BorderRadius.circular(12),
                                    ),
                                    child: Column(
                                      crossAxisAlignment:
                                          CrossAxisAlignment.start,
                                      mainAxisSize: MainAxisSize.min,
                                      children: [
                                        Text(
                                          message.content,
                                          style: const TextStyle(fontSize: 14),
                                        ),
                                        const SizedBox(height: 4),
                                        Text(
                                          '${message.sender} • ${_formatTimestamp(message.timestampAsDateTime)}',
                                          style: TextStyle(
                                            fontSize: 10,
                                            color: Colors.grey.shade600,
                                          ),
                                        ),
                                      ],
                                    ),
                                  ),
                                ),
                              );
                            },
                          ),
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  IconData _getConnectionIcon() {
    switch (_connectionState) {
      case ConnectionState.connected:
        return Icons.wifi;
      case ConnectionState.connecting:
      case ConnectionState.reconnecting:
        return Icons.wifi_find;
      case ConnectionState.disconnected:
        return Icons.wifi_off;
    }
  }

  Color _getConnectionColor() {
    switch (_connectionState) {
      case ConnectionState.connected:
        return Colors.green;
      case ConnectionState.connecting:
      case ConnectionState.reconnecting:
        return Colors.orange;
      case ConnectionState.disconnected:
        return Colors.red;
    }
  }

  String _formatTimestamp(DateTime timestamp) {
    final now = DateTime.now();
    final diff = now.difference(timestamp);

    if (diff.inMinutes < 1) {
      return 'now';
    } else if (diff.inHours < 1) {
      return '${diff.inMinutes}m ago';
    } else if (diff.inDays < 1) {
      return '${diff.inHours}h ago';
    } else {
      return '${timestamp.day}/${timestamp.month} ${timestamp.hour}:${timestamp.minute.toString().padLeft(2, '0')}';
    }
  }
}

/// Main Flutter app
class MpSdkExampleApp extends StatelessWidget {
  const MpSdkExampleApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Owl SDK Flutter Example',
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: Colors.deepPurple),
        useMaterial3: true,
      ),
      home: const MpSdkFlutterExample(),
    );
  }
}

/// Entry point for the Flutter example
void main() {
  runApp(const MpSdkExampleApp());
}
