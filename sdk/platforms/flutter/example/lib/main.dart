import 'dart:typed_data';
import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';

void main() {
  runApp(const MyApp());
}

class MyApp extends StatelessWidget {
  const MyApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Owl SDK Flutter Example',
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: Colors.deepPurple),
        useMaterial3: true,
      ),
      home: const MyHomePage(title: 'Owl SDK Flutter Example'),
    );
  }
}

class MyHomePage extends StatefulWidget {
  const MyHomePage({super.key, required this.title});

  final String title;

  @override
  State<MyHomePage> createState() => _MyHomePageState();
}

class _MyHomePageState extends State<MyHomePage> {
  SdkClient? _sdkClient;
  String _status = 'Not initialized';
  String _connectionStatus = 'Disconnected';
  final List<String> _messages = [];
  final List<String> _logs = [];
  FileResourceHandle? _preparedFileHandle;
  FileUploadResult? _uploadedFile;
  FileResourceHandle? _resolvedFileHandle;
  MediaResource? _resolvedMedia;
  VideoUploadResult? _uploadedVideo;
  String _fileFlowStatus = 'Ready. Start with Prepare Cache.';

  final TextEditingController _usernameController =
      TextEditingController(text: 'test');
  final TextEditingController _passwordController =
      TextEditingController(text: 'password');
  final TextEditingController _messageController = TextEditingController();
  final TextEditingController _recipientController =
      TextEditingController(text: 'recipient');
  final TextEditingController _e2eeChatIdController =
      TextEditingController(text: '8801');
  final TextEditingController _e2eePeerUserIdController =
      TextEditingController(text: '7001');
  final TextEditingController _e2eeCandidatesController =
      TextEditingController(text: '7001,7002');
  String _e2eeRuntimeSnapshot = '{}';

  @override
  void initState() {
    super.initState();
    _initializeSDK();
  }

  @override
  void dispose() {
    _sdkClient?.shutdown();
    _usernameController.dispose();
    _passwordController.dispose();
    _messageController.dispose();
    _recipientController.dispose();
    _e2eeChatIdController.dispose();
    _e2eePeerUserIdController.dispose();
    _e2eeCandidatesController.dispose();
    super.dispose();
  }

  Future<void> _initializeSDK() async {
    try {
      _addLog('Initializing SDK...');

      const config = SdkConfig(
        apiEndpoint: 'https://api.example.com',
        storagePath: null, // Use default
        cacheSizeLimit: 50 * 1024 * 1024, // 50MB
        chunkSize: 512 * 1024, // 512KB
        enableAutoRetry: true,
      );

      _sdkClient = SdkClient(config);
      await _sdkClient!.initialize();

      // Set up messaging listeners
      _sdkClient!.messagingClient.setMessageListener((message) {
        setState(() {
          _messages.add('${message.sender}: ${message.content}');
        });
        _addLog('Received message from ${message.sender}');
      });

      _sdkClient!.messagingClient.setConnectionStateListener((state) {
        setState(() {
          _connectionStatus = state.toString();
        });
        _addLog('Connection state: $state');
      });

      setState(() {
        _status = 'Initialized';
      });
      _addLog('SDK initialized successfully');
    } catch (e) {
      setState(() {
        _status = 'Failed to initialize: $e';
      });
      _addLog('SDK initialization failed: $e');
    }
  }

  Future<void> _login() async {
    if (_sdkClient == null) return;

    try {
      _addLog('Logging in...');
      await _sdkClient!.authManager.login(
        _usernameController.text,
        _passwordController.text,
      );
      setState(() {
        _status = 'Logged in';
      });
      _addLog('Login successful');
    } catch (e) {
      _addLog('Login failed: $e');
      _showError('Login failed: $e');
    }
  }

  Future<void> _logout() async {
    if (_sdkClient == null) return;

    try {
      _addLog('Logging out...');
      await _sdkClient!.authManager.logout();
      setState(() {
        _status = 'Logged out';
        _connectionStatus = 'Disconnected';
      });
      _addLog('Logout successful');
    } catch (e) {
      _addLog('Logout failed: $e');
      _showError('Logout failed: $e');
    }
  }

  Future<void> _connect() async {
    if (_sdkClient == null) return;

    try {
      _addLog('Connecting to messaging...');
      await _sdkClient!.messagingClient.connect();
      _addLog('Connected to messaging');
    } catch (e) {
      _addLog('Connection failed: $e');
      _showError('Connection failed: $e');
    }
  }

  void _disconnect() {
    if (_sdkClient == null) return;

    try {
      _addLog('Disconnecting from messaging...');
      _sdkClient!.messagingClient.disconnect();
      _addLog('Disconnected from messaging');
    } catch (e) {
      _addLog('Disconnect failed: $e');
      _showError('Disconnect failed: $e');
    }
  }

  Future<void> _sendMessage() async {
    if (_sdkClient == null || _messageController.text.isEmpty) return;

    try {
      _addLog('Sending message...');
      await _sdkClient!.messagingClient.sendMessage(
        _messageController.text,
        _recipientController.text,
      );
      setState(() {
        _messages.add('You: ${_messageController.text}');
      });
      _messageController.clear();
      _addLog('Message sent');
    } catch (e) {
      _addLog('Send message failed: $e');
      _showError('Send message failed: $e');
    }
  }

  Future<void> _uploadFile() async {
    if (_sdkClient == null) return;

    try {
      _addLog('Uploading file...');

      // Create a sample file
      final fileData =
          Uint8List.fromList('Hello, World! This is a test file.'.codeUnits);
      final filename = 'test_file_${DateTime.now().millisecondsSinceEpoch}.txt';

      final fileId = await _sdkClient!.fileManager.uploadFile(
        fileData,
        filename,
        onProgress: (current, total) {
          final percent = (current / total * 100).toStringAsFixed(1);
          _addLog('Upload progress: $percent%');
        },
      );

      _addLog('File uploaded successfully: $fileId');
    } catch (e) {
      _addLog('File upload failed: $e');
      _showError('File upload failed: $e');
    }
  }

  Future<void> _prepareLocalCacheDemo() async {
    if (_sdkClient == null) return;

    try {
      _setFileFlowStatus('Preparing local SDK cache...');
      final data = Uint8List.fromList(
        'Mp cache-first file demo ${DateTime.now().toIso8601String()}'
            .codeUnits,
      );
      final handle = await _sdkClient!.fileManager.prepareLocalFile(
        data,
        'cache_first_demo.txt',
        mimeType: 'text/plain',
      );
      setState(() {
        _preparedFileHandle = handle;
        _resolvedFileHandle = null;
        _resolvedMedia = null;
      });
      _setFileFlowStatus('Prepared cache fileId=${handle.fileId}');
    } catch (e) {
      _setFileFlowStatus('Prepare cache failed: $e');
      _showError('Prepare cache failed: $e');
    }
  }

  Future<void> _prepareAndUploadDemo() async {
    if (_sdkClient == null) return;

    try {
      _setFileFlowStatus('Preparing local cache, then uploading...');
      final data = Uint8List.fromList(
        'Mp upload demo ${DateTime.now().toIso8601String()}'.codeUnits,
      );
      final result = await _sdkClient!.fileManager.prepareAndUploadFile(
        data,
        'upload_demo.txt',
        mimeType: 'text/plain',
        uploadOptionsJson: jsonEncode({
          'cache_security_policy': 'PlaintextCache',
        }),
        onProgress: (current, total) {
          final percent = total == 0 ? 0 : (current / total * 100);
          _addLog('Unified upload progress: ${percent.toStringAsFixed(1)}%');
        },
      );
      setState(() {
        _uploadedFile = result;
        _preparedFileHandle = result.cachedHandle;
        _resolvedFileHandle = null;
        _resolvedMedia = null;
      });
      _setFileFlowStatus(
        'Uploaded serverFileId=${result.serverFileId}; localFileId=${result.localFileId}',
      );
    } catch (e) {
      _setFileFlowStatus('Prepare + upload failed: $e');
      _showError('Prepare + upload failed: $e');
    }
  }

  Future<void> _resolveUsablePathDemo() async {
    if (_sdkClient == null) return;
    final fileId = _uploadedFile?.serverFileId ?? _preparedFileHandle?.fileId;
    if (fileId == null || fileId.isEmpty) {
      _showError('Prepare or upload a file first.');
      return;
    }

    try {
      _setFileFlowStatus('Resolving usable path for fileId=$fileId...');
      final handle = await _sdkClient!.fileManager.getOrPrepareFile(
        fileId,
        optionsJson: jsonEncode({
          'variant': {'kind': 'original'},
        }),
      );
      setState(() {
        _resolvedFileHandle = handle;
      });
      _setFileFlowStatus('Usable path ready: ${handle.localPath}');
    } catch (e) {
      _setFileFlowStatus('Get usable path failed: $e');
      _showError('Get usable path failed: $e');
    }
  }

  Future<void> _uploadVideoWithCoverDemo() async {
    if (_sdkClient == null) return;

    try {
      _setFileFlowStatus('Uploading cover first, then video...');
      final cover = Uint8List.fromList(
        'demo cover jpeg placeholder ${DateTime.now().millisecondsSinceEpoch}'
            .codeUnits,
      );
      final video = Uint8List.fromList(
        'demo mp4 placeholder ${DateTime.now().millisecondsSinceEpoch}'
            .codeUnits,
      );
      final result =
          await _sdkClient!.fileManager.prepareAndUploadVideoWithCover(
        video,
        'demo_video.mp4',
        cover,
        'demo_video_cover.jpg',
        optionsJson: jsonEncode({
          'cover': {
            'cover_time_ms': 0,
            'cover_quality': 78,
            'cover_format': 'jpg',
            'cover_source': 'app',
          },
          'transcode': null,
        }),
        onProgress: (current, total) {
          final percent = total == 0 ? 0 : (current / total * 100);
          _addLog('Video workflow progress: ${percent.toStringAsFixed(1)}%');
        },
      );
      setState(() {
        _uploadedVideo = result;
        _uploadedFile = result.video;
        _preparedFileHandle = result.video.cachedHandle;
        _resolvedMedia = null;
      });
      _setFileFlowStatus(
        'Video uploaded: video=${result.video.serverFileId}, cover=${result.cover.serverFileId}',
      );
    } catch (e) {
      _setFileFlowStatus('Video + cover upload failed: $e');
      _showError('Video + cover upload failed: $e');
    }
  }

  Future<void> _resolveMediaDemo() async {
    if (_sdkClient == null) return;
    final fileId = _uploadedVideo?.video.serverFileId ?? _uploadedFile?.serverFileId;
    if (fileId == null || fileId.isEmpty) {
      _showError('Upload a video or file first.');
      return;
    }

    try {
      _setFileFlowStatus('Resolving media resource for fileId=$fileId...');
      final media = await _sdkClient!.fileManager.getOrPrepareMedia(
        fileId,
        optionsJson: jsonEncode({
          'primary': {'kind': 'original'},
          'cover': {'quality': 78},
        }),
      );
      setState(() {
        _resolvedMedia = media;
      });
      _setFileFlowStatus(
        'Media ready: primary=${media.primary?.localPath ?? "-"}, cover=${media.cover?.localPath ?? "missing"}',
      );
    } catch (e) {
      _setFileFlowStatus('Get media failed: $e');
      _showError('Get media failed: $e');
    }
  }

  void _setFileFlowStatus(String status) {
    setState(() {
      _fileFlowStatus = status;
    });
    _addLog(status);
  }

  Future<void> _getPlatformInfo() async {
    try {
      _addLog('Getting platform info...');
      final info = await SdkClient.getPlatformInfo();
      _addLog('Platform info: $info');

      _showDialog('Platform Info', info.toString());
    } catch (e) {
      _addLog('Get platform info failed: $e');
      _showError('Get platform info failed: $e');
    }
  }

  int? _parsePositiveInt(String value) {
    final parsed = int.tryParse(value.trim());
    if (parsed == null || parsed <= 0) {
      return null;
    }
    return parsed;
  }

  Future<void> _injectE2eePeerMapping() async {
    if (_sdkClient == null) return;
    final chatId = _parsePositiveInt(_e2eeChatIdController.text);
    final peerUserId = _parsePositiveInt(_e2eePeerUserIdController.text);
    if (chatId == null || peerUserId == null) {
      _showError('chatId 和 peerUserId 必须是正整数');
      return;
    }

    try {
      await _sdkClient!.e2eeSetChatPeerMapping(
        chatId: chatId,
        peerUserId: peerUserId,
      );
      _addLog(
          'E2EE mapping injected: chatId=$chatId -> peerUserId=$peerUserId');
      await _refreshE2eeRuntimeCapabilities();
    } catch (e) {
      _addLog('E2EE mapping inject failed: $e');
      _showError('E2EE mapping inject failed: $e');
    }
  }

  Future<void> _injectE2eePeerCandidates() async {
    if (_sdkClient == null) return;
    final chatId = _parsePositiveInt(_e2eeChatIdController.text);
    if (chatId == null) {
      _showError('chatId 必须是正整数');
      return;
    }

    final candidates = _e2eeCandidatesController.text
        .split(',')
        .map((value) => int.tryParse(value.trim()))
        .whereType<int>()
        .where((value) => value > 0)
        .toSet()
        .toList();

    if (candidates.isEmpty) {
      _showError('peer candidates 不能为空，格式示例：7001,7002');
      return;
    }

    try {
      await _sdkClient!.e2eeSetChatPeerCandidates(
        chatId: chatId,
        peerUserIds: candidates,
      );
      _addLog('E2EE candidates injected: chatId=$chatId -> $candidates');
      await _refreshE2eeRuntimeCapabilities();
    } catch (e) {
      _addLog('E2EE candidates inject failed: $e');
      _showError('E2EE candidates inject failed: $e');
    }
  }

  Future<void> _refreshE2eeRuntimeCapabilities() async {
    if (_sdkClient == null) return;
    try {
      final caps = await _sdkClient!.e2eeRuntimeCapabilities();
      setState(() {
        _e2eeRuntimeSnapshot = caps.toString();
      });
      _addLog('E2EE runtime capabilities updated: $caps');
    } catch (e) {
      _addLog('E2EE capability fetch failed: $e');
      _showError('E2EE capability fetch failed: $e');
    }
  }

  void _addLog(String message) {
    setState(() {
      _logs.add('${DateTime.now().toIso8601String()}: $message');
    });
    debugPrint(message);
  }

  void _showError(String message) {
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(message),
        backgroundColor: Colors.red,
      ),
    );
  }

  void _showDialog(String title, String content) {
    showDialog(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(title),
        content: SingleChildScrollView(
          child: Text(content),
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

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        backgroundColor: Theme.of(context).colorScheme.inversePrimary,
        title: Text(widget.title),
      ),
      body: SingleChildScrollView(
        padding: const EdgeInsets.all(16.0),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // Status Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Status',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    Text('SDK: $_status'),
                    Text('Connection: $_connectionStatus'),
                    Text(
                        'Authenticated: ${_sdkClient?.authManager.isAuthenticated ?? false}'),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // Authentication Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Authentication',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    TextField(
                      controller: _usernameController,
                      decoration: const InputDecoration(labelText: 'Username'),
                    ),
                    TextField(
                      controller: _passwordController,
                      decoration: const InputDecoration(labelText: 'Password'),
                      obscureText: true,
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        ElevatedButton(
                          onPressed: _login,
                          child: const Text('Login'),
                        ),
                        const SizedBox(width: 8),
                        ElevatedButton(
                          onPressed: _logout,
                          child: const Text('Logout'),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // Messaging Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Messaging',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        ElevatedButton(
                          onPressed: _connect,
                          child: const Text('Connect'),
                        ),
                        const SizedBox(width: 8),
                        ElevatedButton(
                          onPressed: _disconnect,
                          child: const Text('Disconnect'),
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    TextField(
                      controller: _recipientController,
                      decoration: const InputDecoration(labelText: 'Recipient'),
                    ),
                    TextField(
                      controller: _messageController,
                      decoration: const InputDecoration(labelText: 'Message'),
                    ),
                    const SizedBox(height: 8),
                    ElevatedButton(
                      onPressed: _sendMessage,
                      child: const Text('Send Message'),
                    ),
                    const SizedBox(height: 8),
                    Container(
                      height: 100,
                      decoration: BoxDecoration(
                        border: Border.all(color: Colors.grey),
                        borderRadius: BorderRadius.circular(4),
                      ),
                      child: ListView.builder(
                        itemCount: _messages.length,
                        itemBuilder: (context, index) {
                          return Padding(
                            padding: const EdgeInsets.all(4.0),
                            child: Text(_messages[index]),
                          );
                        },
                      ),
                    ),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // E2EE Explicit Mapping Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('E2EE Explicit Mapping',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    TextField(
                      controller: _e2eeChatIdController,
                      decoration: const InputDecoration(labelText: 'Chat ID'),
                      keyboardType: TextInputType.number,
                    ),
                    TextField(
                      controller: _e2eePeerUserIdController,
                      decoration:
                          const InputDecoration(labelText: 'Peer User ID'),
                      keyboardType: TextInputType.number,
                    ),
                    TextField(
                      controller: _e2eeCandidatesController,
                      decoration: const InputDecoration(
                          labelText: 'Peer Candidates (comma separated)'),
                    ),
                    const SizedBox(height: 8),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        ElevatedButton(
                          onPressed: _injectE2eePeerMapping,
                          child: const Text('Inject Mapping'),
                        ),
                        ElevatedButton(
                          onPressed: _injectE2eePeerCandidates,
                          child: const Text('Inject Candidates'),
                        ),
                        ElevatedButton(
                          onPressed: _refreshE2eeRuntimeCapabilities,
                          child: const Text('Refresh E2EE Caps'),
                        ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    Text(
                      'Runtime caps: $_e2eeRuntimeSnapshot',
                      style: const TextStyle(fontSize: 12),
                    ),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // File Operations Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('File Operations',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    Text(
                      _fileFlowStatus,
                      style: Theme.of(context).textTheme.bodyMedium,
                    ),
                    const SizedBox(height: 12),
                    Wrap(
                      spacing: 8,
                      runSpacing: 8,
                      children: [
                        ElevatedButton(
                          onPressed: _prepareLocalCacheDemo,
                          child: const Text('Prepare Cache'),
                        ),
                        ElevatedButton(
                          onPressed: _prepareAndUploadDemo,
                          child: const Text('Prepare + Upload'),
                        ),
                        OutlinedButton(
                          onPressed: _resolveUsablePathDemo,
                          child: const Text('Get Path'),
                        ),
                        OutlinedButton(
                          onPressed: _uploadVideoWithCoverDemo,
                          child: const Text('Video + Cover'),
                        ),
                        OutlinedButton(
                          onPressed: _resolveMediaDemo,
                          child: const Text('Get Media'),
                        ),
                        TextButton(
                          onPressed: _uploadFile,
                          child: const Text('Legacy Upload'),
                        ),
                      ],
                    ),
                    const SizedBox(height: 12),
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.all(12),
                      decoration: BoxDecoration(
                        color:
                            Theme.of(context).colorScheme.surfaceContainerHighest,
                        borderRadius: BorderRadius.circular(8),
                      ),
                      child: Text(
                        [
                          'local fileId: ${_preparedFileHandle?.fileId ?? "-"}',
                          'server fileId: ${_uploadedFile?.serverFileId ?? "-"}',
                          'usable path: ${_resolvedFileHandle?.localPath ?? "-"}',
                          'video id: ${_uploadedVideo?.video.serverFileId ?? "-"}',
                          'cover id: ${_uploadedVideo?.cover.serverFileId ?? "-"}',
                          'media cover path: ${_resolvedMedia?.cover?.localPath ?? "-"}',
                        ].join('\n'),
                        style: Theme.of(context).textTheme.bodySmall,
                      ),
                    ),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // Platform Info Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Platform Info',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    ElevatedButton(
                      onPressed: _getPlatformInfo,
                      child: const Text('Get Platform Info'),
                    ),
                  ],
                ),
              ),
            ),

            const SizedBox(height: 16),

            // Logs Section
            Card(
              child: Padding(
                padding: const EdgeInsets.all(16.0),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('Logs',
                        style: Theme.of(context).textTheme.headlineSmall),
                    const SizedBox(height: 8),
                    Container(
                      height: 200,
                      decoration: BoxDecoration(
                        border: Border.all(color: Colors.grey),
                        borderRadius: BorderRadius.circular(4),
                      ),
                      child: ListView.builder(
                        itemCount: _logs.length,
                        itemBuilder: (context, index) {
                          return Padding(
                            padding: const EdgeInsets.all(2.0),
                            child: Text(
                              _logs[index],
                              style: const TextStyle(fontSize: 12),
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
      ),
    );
  }
}
