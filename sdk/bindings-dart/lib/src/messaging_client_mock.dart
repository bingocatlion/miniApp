/// Deprecated guard for the removed mock messaging client.
///
/// This library is not exported by `package:mp_sdk/mp_sdk.dart`.
/// Production and integration tests must use the FFI-backed messaging client.
library mp_sdk.messaging_client_mock;

import 'types.dart';

const String _removedMockMessage =
    'messaging_client_mock.dart was removed from the production SDK package. '
    'Use package:mp_sdk/mp_sdk.dart with the FFI-backed MessagingClient, '
    'or place test doubles under test/support in the consuming application.';

UnsupportedError _removedMockError() => UnsupportedError(_removedMockMessage);

@Deprecated('Use the FFI-backed MessagingClient from package:mp_sdk/mp_sdk.dart.')
class MessagingClient {
  MessagingClient(SdkConfig config) {
    throw _removedMockError();
  }

  Future<void> initialize() async => throw _removedMockError();

  Stream<Message> get messageStream => throw _removedMockError();

  Stream<ConnectionState> get connectionStateStream => throw _removedMockError();

  void setMessageListener(MessageCallback? listener) => throw _removedMockError();

  void setConnectionStateListener(ConnectionStateCallback? listener) =>
      throw _removedMockError();

  ConnectionState get connectionState => throw _removedMockError();

  bool get isConnected => throw _removedMockError();

  Future<void> connect() async => throw _removedMockError();

  void disconnect() => throw _removedMockError();

  Future<void> sendMessage(String content, String recipient) async =>
      throw _removedMockError();

  Future<List<Message>> getMessageHistory({int limit = 50}) async =>
      throw _removedMockError();

  void simulateIncomingMessage(Message message) => throw _removedMockError();

  void dispose() {}
}
