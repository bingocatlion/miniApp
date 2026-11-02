import 'package:flutter/material.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  runApp(const SimpleExampleApp());
}

class SimpleExampleApp extends StatefulWidget {
  const SimpleExampleApp({super.key});

  @override
  State<SimpleExampleApp> createState() => _SimpleExampleAppState();
}

class _SimpleExampleAppState extends State<SimpleExampleApp> {
  String _status = 'Not initialized';
  SdkClient? _sdkClient;
  bool _isInitialized = false;

  @override
  void initState() {
    super.initState();
    _initializeSDK();
  }

  Future<void> _initializeSDK() async {
    try {
      setState(() {
        _status = 'Initializing SDK...';
      });

      // Create SDK configuration
      final config = SdkConfig(
        apiEndpoint: 'https://api.example.com',
        storagePath: null, // Use default
        cacheSizeLimit: 100 * 1024 * 1024, // 100MB
        chunkSize: 1024 * 1024, // 1MB
        enableAutoRetry: true,
      );

      // Create SDK client.
      _sdkClient = SdkClient(config);
      await _sdkClient!.initialize();
      
      setState(() {
        _status = 'SDK initialized';
        _isInitialized = true;
      });
    } catch (e) {
      setState(() {
        _status = 'Failed to initialize SDK: $e';
      });
    }
  }

  Future<void> _testAuthentication() async {
    if (_sdkClient == null) {
      setState(() {
        _status = 'SDK not initialized';
      });
      return;
    }

    try {
      setState(() {
        _status = 'Testing authentication...';
      });

      // Replace this delay with a real login flow before using protected APIs.
      await Future.delayed(const Duration(milliseconds: 1000));
      
      setState(() {
        _status = 'Authentication test completed';
      });
    } catch (e) {
      setState(() {
        _status = 'Authentication test failed: $e';
      });
    }
  }

  Future<void> _testFileOperations() async {
    if (_sdkClient == null) {
      setState(() {
        _status = 'SDK not initialized';
      });
      return;
    }

    try {
      setState(() {
        _status = 'Testing file operations...';
      });

      // Replace this delay with FileManager queue operations in an app flow.
      await Future.delayed(const Duration(milliseconds: 1500));
      
      setState(() {
        _status = 'File operations test completed';
      });
    } catch (e) {
      setState(() {
        _status = 'File operations test failed: $e';
      });
    }
  }

  Future<void> _testMessaging() async {
    if (_sdkClient == null) {
      setState(() {
        _status = 'SDK not initialized';
      });
      return;
    }

    try {
      setState(() {
        _status = 'Testing messaging...';
      });

      // Replace this delay with MessagingClient connect/send/history calls.
      await Future.delayed(const Duration(milliseconds: 800));
      
      setState(() {
        _status = 'Messaging test completed';
      });
    } catch (e) {
      setState(() {
        _status = 'Messaging test failed: $e';
      });
    }
  }

  @override
  void dispose() {
    _sdkClient?.shutdown();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Owl SDK Example',
      theme: ThemeData(
        primarySwatch: Colors.blue,
        useMaterial3: true,
      ),
      home: Scaffold(
        appBar: AppBar(
          title: const Text('Owl SDK Example'),
          backgroundColor: Theme.of(context).colorScheme.inversePrimary,
        ),
        body: Padding(
          padding: const EdgeInsets.all(16.0),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(16.0),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'SDK Status',
                        style: Theme.of(context).textTheme.headlineSmall,
                      ),
                      const SizedBox(height: 8),
                      Text('Status: $_status'),
                      Text('Initialized: $_isInitialized'),
                      Text('Version: ${SdkClient.getVersion()}'),
                    ],
                  ),
                ),
              ),
              const SizedBox(height: 16),
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(16.0),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        'Test Operations',
                        style: Theme.of(context).textTheme.headlineSmall,
                      ),
                      const SizedBox(height: 16),
                      Wrap(
                        spacing: 8,
                        runSpacing: 8,
                        children: [
                          ElevatedButton(
                            onPressed: _isInitialized ? _testAuthentication : null,
                            child: const Text('Test Auth'),
                          ),
                          ElevatedButton(
                            onPressed: _isInitialized ? _testFileOperations : null,
                            child: const Text('Test Files'),
                          ),
                          ElevatedButton(
                            onPressed: _isInitialized ? _testMessaging : null,
                            child: const Text('Test Messaging'),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
              const SizedBox(height: 16),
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
                      const SizedBox(height: 8),
                      const Text('This example demonstrates the Owl SDK structure and API.'),
                      const SizedBox(height: 8),
                      const Text('Features:'),
                      const Text('• Authentication management'),
                      const Text('• File upload/download with progress'),
                      const Text('• Real-time messaging'),
                      const Text('• Cross-platform support'),
                    ],
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
