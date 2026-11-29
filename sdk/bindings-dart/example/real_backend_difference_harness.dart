import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart' as sdk;
import 'package:mp_sdk/src/auth.dart';
import 'package:mp_sdk/src/error.dart';
import 'package:mp_sdk/src/messaging.dart';
import 'package:mp_sdk/src/types.dart';

String envRequired(String key) {
  final value = Platform.environment[key];
  if (value == null || value.trim().isEmpty) {
    throw StateError('missing required env var: $key');
  }
  return value;
}

int envInt(String key) => int.parse(envRequired(key));

int envIntOrDefault(String key, int defaultValue) {
  final value = Platform.environment[key];
  if (value == null || value.trim().isEmpty) {
    return defaultValue;
  }
  return int.parse(value);
}

const int userPeerType = 1;

String deriveSdkApiEndpoint(String endpoint) {
  final uri = Uri.parse(endpoint);
  if (uri.scheme == 'ws' || uri.scheme == 'wss') {
    final scheme = uri.scheme == 'ws' ? 'http' : 'https';
    return Uri(
      scheme: scheme,
      userInfo: uri.userInfo,
      host: uri.host,
      port: uri.hasPort ? uri.port : null,
    ).toString();
  }
  return endpoint;
}

Future<List<String>> waitForTooLongRecoveryKinds(
  List<SdkUpdateEvent> receivedEvents,
) async {
  for (var attempt = 0; attempt < 50; attempt++) {
    final recoveryKinds = receivedEvents
        .where(
          (event) =>
              event.kind == SdkUpdateEvent.kindHistoryInvalidated ||
              event.kind == SdkUpdateEvent.kindDatabaseRebuilt ||
              event.kind == SdkUpdateEvent.kindSyncCompleted,
        )
        .map((event) => event.kind)
        .toList(growable: false);
    final hasHistoryInvalidated = receivedEvents.any((event) {
      if (event.kind != SdkUpdateEvent.kindHistoryInvalidated) {
        return false;
      }
      final recovery = event.decodeRecoveryEvent();
      return recovery is SdkHistoryInvalidatedEvent &&
          recovery.reason == 'updates_too_long_rebuild';
    });
    final hasDatabaseRebuilt = receivedEvents.any(
      (event) => event.kind == SdkUpdateEvent.kindDatabaseRebuilt,
    );
    final hasSyncCompleted = receivedEvents.any(
      (event) => event.kind == SdkUpdateEvent.kindSyncCompleted,
    );
    if (hasHistoryInvalidated && hasDatabaseRebuilt && hasSyncCompleted) {
      return recoveryKinds;
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }

  return receivedEvents
      .where(
        (event) =>
            event.kind == SdkUpdateEvent.kindHistoryInvalidated ||
            event.kind == SdkUpdateEvent.kindDatabaseRebuilt ||
            event.kind == SdkUpdateEvent.kindSyncCompleted,
      )
      .map((event) => event.kind)
      .toList(growable: false);
}

Future<void> main() async {
  final mode = Platform.environment['SMOKE_MODE'] ?? 'offline_difference';
  final apiEndpoint = envRequired('DART_API_ENDPOINT');
  final appId = envInt('APP_ID');
  final receiverUserId = envInt('RECEIVER_PROTOCOL_USER_ID');
  final senderUserId = envInt('SENDER_PROTOCOL_USER_ID');
  final receiverAuthJson = envRequired('RECEIVER_AUTH_JSON');
  final senderAuthJson = Platform.environment['SENDER_AUTH_JSON'];
  // SDK storage directory (not a .sqlite file): updates live in <dir>/updates_storage.db.
  final storagePath = envRequired('STORAGE_DIR');
  final expectedText = envRequired('MESSAGE_TEXT');
  final requireAppSend = mode == 'app_send';
  final requireDialogState = mode == 'dialog_state';
  final requireE2eeQtsFailureMetrics =
      mode == 'e2ee_qts_decrypt_failure_metrics';
  final requireExplicitReconnect = mode == 'explicit_reconnect';
  final requireOnlineSendOnly = mode == 'online_send_only';
  final requireTooLongListener = mode == 'offline_difference_too_long_listener';
  final requireModeration501 = mode == 'moderation_501';
  final requireInitConnectionForbidden = mode == 'init_connection_501';
  final requireAuthorizationTtl = mode == 'authorization_ttl';
  final requirePublicLogout503 = mode == 'public_logout_503';
  final requirePublicLogoutSuccess = mode == 'public_logout_success';

  if (requireE2eeQtsFailureMetrics) {
    final chatId = envIntOrDefault('E2EE_CHAT_ID', 7002);
    final peerUserId = envIntOrDefault('E2EE_PEER_USER_ID', senderUserId);
    final client = sdk.SdkClient(
      sdk.SdkConfig(
        appId: appId,
        apiEndpoint: deriveSdkApiEndpoint(apiEndpoint),
        preferredStorageBackend: sdk.StorageBackendType.memory,
      ),
    );
    await client.initialize();
    try {
      await client.configureProtocolRuntimeWithStorage(
        userId: receiverUserId.toString(),
        accessToken: 'AUTH_JSON:$receiverAuthJson',
        serverUrl: apiEndpoint,
        preferredStorageBackend: sdk.StorageBackendType.sqlite,
        storagePath: storagePath,
        appId: appId,
      );
      client.e2eeInitPrivateRuntime(
        userId: receiverUserId,
        deviceId: 'dart-service-smoke-receiver-device',
      );
      client.e2eeAttachPrivateRuntimeToUpdates();
      client.e2eeSetChatPeerMapping(chatId, peerUserId);

      final before = await client.getE2eeMetricsSnapshot();
      var syncFailed = false;
      var after = before;
      for (var attempt = 0; attempt < 5; attempt++) {
        try {
          await client.triggerUpdatesSyncOnce();
        } catch (_) {
          syncFailed = true;
        }
        after = await client.getE2eeMetricsSnapshot();
        if (after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal &&
            after.decryptFailureTotal > before.decryptFailureTotal) {
          break;
        }
      }

      if (after.e2eeSyncBatchTotal != before.e2eeSyncBatchTotal) {
        throw StateError(
          'Dart App-facing e2eeSyncBatchTotal changed on failed batch: '
          'before=${before.e2eeSyncBatchTotal} after=${after.e2eeSyncBatchTotal}',
        );
      }
      if (after.e2eeSyncRollbackTotal <= before.e2eeSyncRollbackTotal) {
        throw StateError(
          'Dart App-facing e2eeSyncRollbackTotal did not advance: '
          'before=${before.e2eeSyncRollbackTotal} after=${after.e2eeSyncRollbackTotal}',
        );
      }
      if (after.decryptFailureTotal <= before.decryptFailureTotal) {
        throw StateError(
          'Dart App-facing decryptFailureTotal did not advance: '
          'before=${before.decryptFailureTotal} after=${after.decryptFailureTotal}',
        );
      }

      print(
        'dart_real_backend_e2ee_qts_decrypt_failure_metrics_harness ok: '
        'batch_before=${before.e2eeSyncBatchTotal} '
        'batch_after=${after.e2eeSyncBatchTotal} '
        'sync_returned_error=$syncFailed '
        'rollback_before=${before.e2eeSyncRollbackTotal} '
        'rollback_after=${after.e2eeSyncRollbackTotal} '
        'decrypt_failure_before=${before.decryptFailureTotal} '
        'decrypt_failure_after=${after.decryptFailureTotal}',
      );
      return;
    } finally {
      client.dispose();
    }
  }

  final authManager = AuthManager(apiEndpoint);
  final messagingClient = MessagingClient(
    apiEndpoint,
    authManager,
    preferredStorageBackend: StorageBackendType.sqlite,
    storagePath: storagePath,
  );

  if (requireAuthorizationTtl) {
    try {
      await messagingClient.configureProtocolRuntimeWithStorage(
        userId: receiverUserId.toString(),
        accessToken: 'AUTH_JSON:$receiverAuthJson',
        serverUrl: apiEndpoint,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: storagePath,
        appId: appId,
      );

      final response = await messagingClient.accountSetAuthorizationTtlRaw(
        Uint8List.fromList(const [0x08, 30]),
      );
      if (response.length != 2 || response[0] != 0x08 || response[1] != 0x01) {
        throw StateError(
          'Dart App-facing authorization TTL did not return protobuf Bool=true: '
          '$response',
        );
      }

      var outOfRangeRejected = false;
      try {
        await messagingClient.accountSetAuthorizationTtlRaw(
          Uint8List.fromList(const [0x08, 0]),
        );
      } catch (_) {
        outOfRangeRejected = true;
      }
      if (!outOfRangeRejected) {
        throw StateError(
          'Dart App-facing authorization TTL accepted zero days locally',
        );
      }

      print(
        'dart_real_backend_authorization_ttl_harness ok: '
        'authorization_ttl_days=30 '
        'response_bool=true '
        'authorization_ttl_days=0 rejected_locally=true',
      );
      return;
    } finally {
      await messagingClient.dispose();
    }
  }

  if (requirePublicLogout503 || requirePublicLogoutSuccess) {
    final accessToken = envRequired('AUTH_ACCESS_TOKEN');
    final logoutAuth = AuthManager(deriveSdkApiEndpoint(apiEndpoint));
    try {
      await logoutAuth.loginWithToken(accessToken);
      if (requirePublicLogout503) {
        try {
          await logoutAuth.logout();
        } catch (error) {
          if (!isBackendApiErrorWithCode(error, 503)) {
            throw StateError(
              'Dart App-facing Logout expected Backend 503, got $error',
            );
          }
          final retainedToken = await logoutAuth.getToken();
          if (retainedToken != accessToken) {
            throw StateError(
              'Dart App-facing Logout cleared the local token after Backend 503',
            );
          }
          print(
            'dart_real_backend_public_logout_503_harness ok: '
            'local_token_retained=true',
          );
          return;
        }
        throw StateError(
          'Dart App-facing Logout unexpectedly succeeded during Backend 503',
        );
      }

      await logoutAuth.logout();
      if (await logoutAuth.getToken() != null) {
        throw StateError(
          'Dart App-facing Logout retained local token after Backend success',
        );
      }
      print(
        'dart_real_backend_public_logout_success_harness ok: '
        'local_token_cleared=true',
      );
      return;
    } finally {
      logoutAuth.dispose();
      await messagingClient.dispose();
    }
  }

  if (requireOnlineSendOnly) {
    final normalizedSenderAuthJson = senderAuthJson;
    if (normalizedSenderAuthJson == null ||
        normalizedSenderAuthJson.trim().isEmpty) {
      throw StateError('missing required env var: SENDER_AUTH_JSON');
    }
    final senderApiEndpoint =
        Platform.environment['DART_SENDER_API_ENDPOINT'] ?? apiEndpoint;
    final senderStoragePath =
        Platform.environment['SENDER_STORAGE_DIR'] ?? '${storagePath}_sender';
    final senderAuthManager = AuthManager(senderApiEndpoint);
    final senderMessagingClient = MessagingClient(
      senderApiEndpoint,
      senderAuthManager,
      preferredStorageBackend: StorageBackendType.sqlite,
      storagePath: senderStoragePath,
    );
    try {
      await senderMessagingClient.configureProtocolRuntimeWithStorage(
        userId: senderUserId.toString(),
        accessToken: 'AUTH_JSON:$normalizedSenderAuthJson',
        serverUrl: senderApiEndpoint,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: senderStoragePath,
        appId: appId,
      );
      await senderMessagingClient.sendMessage(
        expectedText,
        receiverUserId.toString(),
      );
      print(
        'dart_real_backend_online_send_only_harness ok: '
        'sender_id=$senderUserId '
        'receiver_id=$receiverUserId '
        'text=$expectedText',
      );
      return;
    } finally {
      senderMessagingClient.dispose();
      await messagingClient.dispose();
    }
  }

  if (requireAppSend || requireDialogState) {
    final senderStoragePath =
        Platform.environment['SENDER_STORAGE_DIR'] ?? '${storagePath}_sender';
    final normalizedSenderAuthJson = senderAuthJson;
    if (normalizedSenderAuthJson == null ||
        normalizedSenderAuthJson.trim().isEmpty) {
      throw StateError('missing required env var: SENDER_AUTH_JSON');
    }
    final senderApiEndpoint =
        Platform.environment['DART_SENDER_API_ENDPOINT'] ?? apiEndpoint;
    final senderAuthManager = AuthManager(senderApiEndpoint);
    final senderMessagingClient = MessagingClient(
      senderApiEndpoint,
      senderAuthManager,
      preferredStorageBackend: StorageBackendType.sqlite,
      storagePath: senderStoragePath,
    );
    try {
      await senderMessagingClient.configureProtocolRuntimeWithStorage(
        userId: senderUserId.toString(),
        accessToken: 'AUTH_JSON:$normalizedSenderAuthJson',
        serverUrl: senderApiEndpoint,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: senderStoragePath,
        appId: appId,
      );
      final sentMessageIds = <int>[];
      Future<void> sendExpectedMessage(String text) async {
        await senderMessagingClient.sendMessage(
          text,
          receiverUserId.toString(),
        );
      }

      await sendExpectedMessage(expectedText);
      if (requireDialogState) {
        await sendExpectedMessage('$expectedText-followup');
      }

      await messagingClient.configureProtocolRuntimeWithStorage(
        userId: receiverUserId.toString(),
        accessToken: 'AUTH_JSON:$receiverAuthJson',
        serverUrl: apiEndpoint,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: storagePath,
        appId: appId,
      );
      final backendName = await messagingClient.getUpdatesStorageBackendName();
      if (backendName != 'rusqlite') {
        throw StateError('expected rusqlite updates storage, got $backendName');
      }
      final before = await messagingClient.getHoleMetricsSnapshot();
      List<Message> messages = const [];
      for (var attempt = 0; attempt < 20; attempt++) {
        messages = await messagingClient.getUserMessageHistory(
          userId: senderUserId.toString(),
          limit: 20,
        );
        if (messages.any((message) => message.content == expectedText)) {
          break;
        }
        await Future<void>.delayed(const Duration(milliseconds: 250));
      }
      final after = await messagingClient.getHoleMetricsSnapshot();
      final recovered = messages
          .where((message) => message.content == expectedText)
          .toList(growable: false);
      if (recovered.isEmpty) {
        throw StateError(
          'Dart App-facing app_send did not recover sent text: $expectedText; '
          'returned=${messages.map((message) => message.content).toList()}',
        );
      }
      if (after.historyFetchTotal != before.historyFetchTotal) {
        throw StateError(
          'Dart App-facing app_send recovery should not call messages.getHistory: '
          'before=${before.historyFetchTotal} after=${after.historyFetchTotal}',
        );
      }
      if (requireDialogState) {
        final followup = messages
            .where((message) => message.content == '$expectedText-followup')
            .toList(growable: false);
        if (followup.isEmpty) {
          throw StateError(
            'Dart App-facing dialog_state did not recover followup text: '
            '$expectedText-followup; returned='
            '${messages.map((message) => message.content).toList()}',
          );
        }
        sentMessageIds.add(int.parse(recovered.first.id));
        sentMessageIds.add(int.parse(followup.first.id));

        Future<SdkDialogSummary> requireDialog(String phase) async {
          for (var attempt = 0; attempt < 20; attempt++) {
            final dialog = await messagingClient.getLocalDialog(
              peerType: userPeerType,
              peerId: senderUserId,
            );
            if (dialog != null) {
              return dialog;
            }
            await Future<void>.delayed(const Duration(milliseconds: 100));
          }
          throw StateError(
            'Dart App-facing dialog_state missing dialog after $phase',
          );
        }

        final unreadDialog = await requireDialog('delivery');
        if (unreadDialog.unreadCount < 2) {
          throw StateError(
            'Dart App-facing dialog_state unreadCount did not reflect delivery: '
            'unread=${unreadDialog.unreadCount}',
          );
        }
        if (unreadDialog.topMessage != sentMessageIds.last) {
          throw StateError(
            'Dart App-facing dialog_state topMessage did not use latest message: '
            'top=${unreadDialog.topMessage} expected=${sentMessageIds.last}',
          );
        }

        await messagingClient.markAsRead(
          peerType: userPeerType,
          peerId: senderUserId,
          maxMessageId: sentMessageIds.last,
        );
        await messagingClient.getUserMessageHistory(
          userId: senderUserId.toString(),
          limit: 20,
        );
        await messagingClient.triggerUpdatesSyncOnce();
        final readDialog = await requireDialog('readHistory');
        if (readDialog.unreadCount != 0) {
          throw StateError(
            'Dart App-facing dialog_state readHistory did not clear unreadCount: '
            'unread=${readDialog.unreadCount}',
          );
        }
        if (readDialog.readInboxMax < sentMessageIds.last) {
          throw StateError(
            'Dart App-facing dialog_state readHistory did not advance readInboxMax: '
            'read=${readDialog.readInboxMax} expected>=${sentMessageIds.last}',
          );
        }

        await messagingClient.deleteMessages(
          peerType: userPeerType,
          peerId: senderUserId,
          messageIds: [sentMessageIds.last],
          revoke: false,
        );
        await messagingClient.getUserMessageHistory(
          userId: senderUserId.toString(),
          limit: 20,
        );
        await messagingClient.triggerUpdatesSyncOnce();
        final deletedDialog = await requireDialog('deleteMessages');
        if (deletedDialog.topMessage != sentMessageIds.first) {
          throw StateError(
            'Dart App-facing dialog_state deleteMessages did not recompute topMessage: '
            'top=${deletedDialog.topMessage} expected=${sentMessageIds.first}',
          );
        }
        print(
          'dart_real_backend_dialog_state_harness ok: '
          'sender_id=$senderUserId '
          'receiver_id=$receiverUserId '
          'first_message_id=${sentMessageIds.first} '
          'deleted_message_id=${sentMessageIds.last} '
          'unread_before_read=${unreadDialog.unreadCount} '
          'unread_after_read=${readDialog.unreadCount} '
          'top_after_delete=${deletedDialog.topMessage} '
          'backend=$backendName '
          'history_fetch_total=${after.historyFetchTotal} '
          'text=$expectedText',
        );
        return;
      }
      print(
        'dart_real_backend_app_send_harness ok: '
        'sender_id=$senderUserId '
        'receiver_id=$receiverUserId '
        'message_id=${recovered.first.id} '
        'backend=$backendName '
        'history_fetch_total=${after.historyFetchTotal} '
        'text=$expectedText',
      );
      return;
    } finally {
      senderMessagingClient.dispose();
      await messagingClient.dispose();
    }
  }

  final receivedEvents = <SdkUpdateEvent>[];
  if (requireTooLongListener) {
    await messagingClient.setUpdateListener(receivedEvents.add);
  }

  Future<void> configureRuntime() {
    return messagingClient.configureProtocolRuntimeWithStorage(
      userId: receiverUserId.toString(),
      accessToken: 'AUTH_JSON:$receiverAuthJson',
      serverUrl: apiEndpoint,
      preferredStorageBackend: StorageBackendType.sqlite,
      storagePath: storagePath,
      appId: appId,
    );
  }

  await configureRuntime();

  if (requireInitConnectionForbidden) {
    const request = <int>[
      0x08,
      0xa9,
      0x46,
      0x12,
      0x09,
      0x73,
      0x64,
      0x6b,
      0x2d,
      0x73,
      0x6d,
      0x6f,
      0x6b,
      0x65,
      0x52,
      0x1d,
      0x08,
      0x01,
      0x12,
      0x0e,
      0x68,
      0x65,
      0x6c,
      0x70,
      0x2e,
      0x67,
      0x65,
      0x74,
      0x43,
      0x6f,
      0x6e,
      0x66,
      0x69,
      0x67,
      0x18,
      0xeb,
      0xb0,
      0xe4,
      0xa7,
      0xfc,
      0xff,
      0xff,
      0xff,
      0xff,
      0x01,
    ];
    try {
      await messagingClient.initConnectionRaw(Uint8List.fromList(request));
    } on sdk.ApiError catch (error) {
      if (error.code != 403) {
        throw StateError(
          'initConnection returned API ${error.code}, expected 403',
        );
      }
      print('dart_real_backend_init_connection_403_harness ok');
      await messagingClient.dispose();
      return;
    } catch (error) {
      throw StateError('initConnection did not reach Backend API 403: $error');
    }
    throw StateError('initConnection unexpectedly succeeded; expected API 403');
  }

  if (requireModeration501) {
    final channelId = envIntOrDefault('MODERATION_CHANNEL_ID', 7001);
    final channelAccessHash = envIntOrDefault(
      'MODERATION_CHANNEL_ACCESS_HASH',
      1,
    );
    final messageId = envIntOrDefault('MODERATION_MESSAGE_ID', 1);

    Future<void> requireApi501(
      String operation,
      Future<void> Function() call,
    ) async {
      try {
        await call();
      } on sdk.ApiError catch (error) {
        if (error.code != 501) {
          throw StateError(
            '$operation returned API ${error.code}, expected 501: '
            '${error.message}',
          );
        }
        return;
      }
      throw StateError('$operation unexpectedly succeeded; expected API 501');
    }

    await requireApi501(
      'channels.reportSpam',
      () => messagingClient.reportChannelSpam(
        channelId: channelId,
        channelAccessHash: channelAccessHash,
        targetUserId: senderUserId,
        messageIds: [messageId],
      ),
    );
    await requireApi501(
      'channels.reportAntiSpamFalsePositive',
      () => messagingClient.reportChannelAntiSpamFalsePositive(
        channelId: channelId,
        channelAccessHash: channelAccessHash,
        messageId: messageId,
      ),
    );
    print(
      'dart_real_backend_moderation_501_harness ok: '
      'channel_id=$channelId message_id=$messageId',
    );
    await messagingClient.dispose();
    return;
  }

  final backendName = await messagingClient.getUpdatesStorageBackendName();
  if (backendName != 'rusqlite') {
    throw StateError('expected rusqlite updates storage, got $backendName');
  }

  final before = await messagingClient.getHoleMetricsSnapshot();
  final messages = await messagingClient.getUserMessageHistory(
    userId: senderUserId.toString(),
    limit: 20,
  );
  final after = await messagingClient.getHoleMetricsSnapshot();

  if (requireTooLongListener) {
    final recoveryKinds = await waitForTooLongRecoveryKinds(receivedEvents);
    final hasHistoryInvalidated = receivedEvents.any((event) {
      if (event.kind != SdkUpdateEvent.kindHistoryInvalidated) {
        return false;
      }
      final recovery = event.decodeRecoveryEvent();
      return recovery is SdkHistoryInvalidatedEvent &&
          recovery.reason == 'updates_too_long_rebuild';
    });
    final hasDatabaseRebuilt = receivedEvents.any(
      (event) => event.kind == SdkUpdateEvent.kindDatabaseRebuilt,
    );
    final hasSyncCompleted = receivedEvents.any(
      (event) => event.kind == SdkUpdateEvent.kindSyncCompleted,
    );
    if (!hasHistoryInvalidated || !hasDatabaseRebuilt || !hasSyncCompleted) {
      throw StateError(
        'Dart App-facing listener did not receive complete tooLong recovery events: '
        'kinds=$recoveryKinds',
      );
    }
    print(
      'dart_real_backend_difference_too_long_listener_harness ok: '
      'peer_id=$senderUserId '
      'backend=$backendName '
      'hole_open_total=${after.holeOpenTotal} '
      'hole_close_total=${after.holeCloseTotal} '
      'history_fetch_total=${after.historyFetchTotal} '
      'events=${recoveryKinds.join(",")}',
    );
    await messagingClient.dispose();
    return;
  }

  final recovered =
      messages.where((message) => message.content == expectedText).toList();
  if (recovered.isEmpty) {
    throw StateError(
      'Dart App-facing history did not contain expected text: $expectedText; '
      'returned=${messages.map((message) => message.content).toList()}',
    );
  }
  if (after.holeOpenTotal <= before.holeOpenTotal) {
    throw StateError(
      'holeOpenTotal did not increase: '
      'before=${before.holeOpenTotal} after=${after.holeOpenTotal}',
    );
  }
  if (after.holeCloseTotal <= before.holeCloseTotal) {
    throw StateError(
      'holeCloseTotal did not increase after difference recovery: '
      'before=${before.holeCloseTotal} after=${after.holeCloseTotal}',
    );
  }
  if (after.historyFetchTotal != before.historyFetchTotal) {
    throw StateError(
      'Dart App-facing difference recovery should not call messages.getHistory: '
      'before=${before.historyFetchTotal} after=${after.historyFetchTotal}',
    );
  }

  if (requireExplicitReconnect) {
    await messagingClient.disconnect();
    await configureRuntime();
    final reconnectBefore = await messagingClient.getHoleMetricsSnapshot();
    final messagesAfterReconnect = await messagingClient.getUserMessageHistory(
      userId: senderUserId.toString(),
      limit: 20,
    );
    final reconnectAfter = await messagingClient.getHoleMetricsSnapshot();
    final recoveredAfterReconnect = messagesAfterReconnect
        .where((message) => message.content == expectedText)
        .toList();
    if (recoveredAfterReconnect.isEmpty) {
      throw StateError(
        'Dart App-facing history did not contain expected text after reconnect: '
        '$expectedText; returned='
        '${messagesAfterReconnect.map((message) => message.content).toList()}',
      );
    }
    if (reconnectAfter.historyFetchTotal != reconnectBefore.historyFetchTotal) {
      throw StateError(
        'Dart App-facing reconnect recovery should not call messages.getHistory: '
        'before=${reconnectBefore.historyFetchTotal} '
        'after=${reconnectAfter.historyFetchTotal}',
      );
    }
    print(
      'dart_real_backend_explicit_reconnect_harness ok: '
      'peer_id=$senderUserId '
      'first_message_id=${recovered.first.id} '
      'second_message_id=${recoveredAfterReconnect.first.id} '
      'backend=$backendName '
      'first_hole_open_total=${after.holeOpenTotal} '
      'first_hole_close_total=${after.holeCloseTotal} '
      'second_hole_open_total=${reconnectAfter.holeOpenTotal} '
      'second_hole_close_total=${reconnectAfter.holeCloseTotal} '
      'text=$expectedText',
    );
    await messagingClient.dispose();
    return;
  }

  print(
    'dart_real_backend_difference_harness ok: '
    'peer_id=$senderUserId '
    'message_id=${recovered.first.id} '
    'backend=$backendName '
    'hole_open_total=${after.holeOpenTotal} '
    'hole_hit_total=${after.holeHitTotal} '
    'hole_close_total=${after.holeCloseTotal} '
    'history_fetch_total=${after.historyFetchTotal} '
    'text=$expectedText',
  );
}
