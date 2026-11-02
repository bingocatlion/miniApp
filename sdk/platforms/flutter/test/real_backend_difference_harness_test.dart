import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';
import 'package:mp_sdk/mp_sdk.dart' as dart_sdk;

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

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('recovers scoped history from real backend difference', () async {
    final mode = Platform.environment['SMOKE_MODE'] ?? 'offline_difference';
    final apiEndpoint = envRequired('FLUTTER_API_ENDPOINT');
    final appId = envInt('APP_ID');
    final receiverUserId = envInt('RECEIVER_PROTOCOL_USER_ID');
    final senderUserId = envInt('SENDER_PROTOCOL_USER_ID');
    final receiverAuthJson = envRequired('RECEIVER_AUTH_JSON');
    final senderAuthJson = Platform.environment['SENDER_AUTH_JSON'];
    // SDK storage directory (not a .sqlite file).
    final storagePath = envRequired('STORAGE_DIR');
    final expectedText = envRequired('MESSAGE_TEXT');
    final requireAppSend = mode == 'app_send';
    final requireDialogState = mode == 'dialog_state';
    final requireE2eeQtsFailureMetrics =
        mode == 'e2ee_qts_decrypt_failure_metrics';
    final requireExplicitReconnect = mode == 'explicit_reconnect';
    final requireTooLongListener =
        mode == 'offline_difference_too_long_listener';
    final requireModeration501 = mode == 'moderation_501';
    final requireInitConnectionForbidden = mode == 'init_connection_501';
    final requireAuthorizationTtl = mode == 'authorization_ttl';

    SdkClient newClient() => SdkClient(
      SdkConfig(
        apiEndpoint: apiEndpoint,
        appId: appId,
        preferredStorageBackend: StorageBackendType.sqlite,
        storagePath: storagePath,
      ),
    );

    Future<void> configureRuntime(MessagingClient messagingClient) {
      return messagingClient.configureProtocolRuntime(
        userId: receiverUserId.toString(),
        accessToken: 'AUTH_JSON:$receiverAuthJson',
      );
    }

    final client = newClient();
    await client.initialize();

    try {
      final messagingClient = client.messagingClient;

      if (requireAuthorizationTtl) {
        await configureRuntime(messagingClient);
        final response = await messagingClient.accountSetAuthorizationTtlRaw(
          Uint8List.fromList(const [0x08, 30]),
        );
        expect(response, orderedEquals(const [0x08, 0x01]));
        await expectLater(
          messagingClient.accountSetAuthorizationTtlRaw(
            Uint8List.fromList(const [0x08, 0]),
          ),
          throwsA(isA<dart_sdk.InvalidInputError>()),
        );
        // The smoke script parses this line as the App-facing proof artifact.
        // ignore: avoid_print
        print(
          'flutter_real_backend_authorization_ttl_harness ok: '
          'authorization_ttl_days=30 response_bool=true '
          'authorization_ttl_days=0 rejected_locally=true',
        );
        return;
      }

      if (requireInitConnectionForbidden) {
        await configureRuntime(messagingClient);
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
        await expectLater(
          messagingClient.initConnectionRaw(Uint8List.fromList(request)),
          throwsA(
            isA<dart_sdk.ApiError>().having(
              (error) => error.code,
              'code',
              403,
            ),
          ),
        );
        // ignore: avoid_print
        print('flutter_real_backend_init_connection_403_harness ok');
        return;
      }

      if (requireModeration501) {
        final channelId = envIntOrDefault('MODERATION_CHANNEL_ID', 7001);
        final channelAccessHash = envIntOrDefault(
          'MODERATION_CHANNEL_ACCESS_HASH',
          1,
        );
        final messageId = envIntOrDefault('MODERATION_MESSAGE_ID', 1);
        await configureRuntime(messagingClient);

        Future<void> requireApi501(
          String operation,
          Future<void> Function() call,
        ) async {
          try {
            await call();
          } on ApiError catch (error) {
            expect(error.apiCode, 501, reason: '$operation: ${error.message}');
            return;
          }
          fail('$operation unexpectedly succeeded; expected API 501');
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
        // The smoke script parses this line as the App-facing proof artifact.
        // ignore: avoid_print
        print(
          'flutter_real_backend_moderation_501_harness ok: '
          'channel_id=$channelId message_id=$messageId',
        );
        return;
      }

      if (requireE2eeQtsFailureMetrics) {
        final chatId = envIntOrDefault('E2EE_CHAT_ID', 7003);
        final peerUserId = envIntOrDefault('E2EE_PEER_USER_ID', senderUserId);
        await messagingClient.configureProtocolRuntime(
          userId: receiverUserId.toString(),
          accessToken: 'AUTH_JSON:$receiverAuthJson',
        );
        messagingClient.e2eeInitPrivateRuntime(
          userId: receiverUserId,
          deviceId: 'flutter-service-smoke-receiver-device',
        );
        messagingClient.e2eeAttachPrivateRuntimeToUpdates();
        messagingClient.e2eeSetChatPeerMapping(chatId, peerUserId);

        final before = messagingClient.getE2eeMetricsSnapshot();
        var syncFailed = false;
        var after = before;
        for (var attempt = 0; attempt < 5; attempt++) {
          try {
            await messagingClient.triggerUpdatesSyncOnce();
          } catch (_) {
            syncFailed = true;
          }
          after = messagingClient.getE2eeMetricsSnapshot();
          if (after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal &&
              after.decryptFailureTotal > before.decryptFailureTotal) {
            break;
          }
        }

        expect(after.e2eeSyncBatchTotal, before.e2eeSyncBatchTotal);
        expect(
          after.e2eeSyncRollbackTotal,
          greaterThan(before.e2eeSyncRollbackTotal),
        );
        expect(
          after.decryptFailureTotal,
          greaterThan(before.decryptFailureTotal),
        );

        // The smoke script parses this line as the App-facing proof artifact.
        // Keep the prefix stable.
        // ignore: avoid_print
        print(
          'flutter_real_backend_e2ee_qts_decrypt_failure_metrics_harness ok: '
          'batch_before=${before.e2eeSyncBatchTotal} '
          'batch_after=${after.e2eeSyncBatchTotal} '
          'sync_returned_error=$syncFailed '
          'rollback_before=${before.e2eeSyncRollbackTotal} '
          'rollback_after=${after.e2eeSyncRollbackTotal} '
          'decrypt_failure_before=${before.decryptFailureTotal} '
          'decrypt_failure_after=${after.decryptFailureTotal}',
        );
        return;
      }

      final receivedEvents = <SdkUpdateEvent>[];

      if (requireAppSend || requireDialogState) {
        final normalizedSenderAuthJson = senderAuthJson;
        if (normalizedSenderAuthJson == null ||
            normalizedSenderAuthJson.trim().isEmpty) {
          throw StateError('missing required env var: SENDER_AUTH_JSON');
        }
        final senderClient = SdkClient(
          SdkConfig(
            apiEndpoint:
                Platform.environment['FLUTTER_SENDER_API_ENDPOINT'] ??
                apiEndpoint,
            appId: appId,
            preferredStorageBackend: StorageBackendType.sqlite,
            storagePath:
                Platform.environment['SENDER_STORAGE_DIR'] ??
                '${storagePath}_sender',
          ),
        );
        await senderClient.initialize();
        try {
          final senderMessagingClient = senderClient.messagingClient;
          await senderMessagingClient.configureProtocolRuntime(
            userId: senderUserId.toString(),
            accessToken: 'AUTH_JSON:$normalizedSenderAuthJson',
          );
          await senderMessagingClient.sendMessage(
            expectedText,
            receiverUserId.toString(),
          );
          if (requireDialogState) {
            await senderMessagingClient.sendMessage(
              '$expectedText-followup',
              receiverUserId.toString(),
            );
          }

          await configureRuntime(messagingClient);
          final backendName = messagingClient.getUpdatesStorageBackendName();
          expect(backendName, 'rusqlite');
          final before = messagingClient.getHoleMetricsSnapshot();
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
          final after = messagingClient.getHoleMetricsSnapshot();
          final recovered = messages
              .where((message) => message.content == expectedText)
              .toList(growable: false);
          expect(
            recovered,
            isNotEmpty,
            reason:
                'returned=${messages.map((message) => message.content).toList()}',
          );
          expect(after.historyFetchTotal, before.historyFetchTotal);
          if (requireDialogState) {
            final followup = messages
                .where((message) => message.content == '$expectedText-followup')
                .toList(growable: false);
            expect(
              followup,
              isNotEmpty,
              reason:
                  'returned=${messages.map((message) => message.content).toList()}',
            );
            final firstMessageId = int.parse(recovered.first.id);
            final latestMessageId = int.parse(followup.first.id);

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
                'Flutter App-facing dialog_state missing dialog after $phase',
              );
            }

            final unreadDialog = await requireDialog('delivery');
            expect(unreadDialog.unreadCount, greaterThanOrEqualTo(2));
            expect(unreadDialog.topMessage, latestMessageId);

            await messagingClient.markAsRead(
              peerType: userPeerType,
              peerId: senderUserId,
              maxMessageId: latestMessageId,
            );
            messagingClient.triggerUpdatesSyncOnce();
            final readDialog = await requireDialog('readHistory');
            expect(readDialog.unreadCount, 0);
            expect(
              readDialog.readInboxMax,
              greaterThanOrEqualTo(latestMessageId),
            );

            await messagingClient.deleteMessages(
              peerType: userPeerType,
              peerId: senderUserId,
              messageIds: [latestMessageId],
              revoke: false,
            );
            messagingClient.triggerUpdatesSyncOnce();
            final deletedDialog = await requireDialog('deleteMessages');
            expect(deletedDialog.topMessage, firstMessageId);
            // The smoke script parses this line as the App-facing proof artifact.
            // Keep the prefix stable.
            // ignore: avoid_print
            print(
              'flutter_real_backend_dialog_state_harness ok: '
              'sender_id=$senderUserId '
              'receiver_id=$receiverUserId '
              'first_message_id=$firstMessageId '
              'deleted_message_id=$latestMessageId '
              'unread_before_read=${unreadDialog.unreadCount} '
              'unread_after_read=${readDialog.unreadCount} '
              'top_after_delete=${deletedDialog.topMessage} '
              'backend=$backendName '
              'history_fetch_total=${after.historyFetchTotal} '
              'text=$expectedText',
            );
            return;
          }
          // The smoke script parses this line as the App-facing proof artifact.
          // Keep the prefix stable.
          // ignore: avoid_print
          print(
            'flutter_real_backend_app_send_harness ok: '
            'sender_id=$senderUserId '
            'receiver_id=$receiverUserId '
            'message_id=${recovered.first.id} '
            'backend=$backendName '
            'history_fetch_total=${after.historyFetchTotal} '
            'text=$expectedText',
          );
          return;
        } finally {
          await senderClient.shutdown();
        }
      }

      if (requireTooLongListener) {
        messagingClient.setUpdateListener(receivedEvents.add);
      }

      await configureRuntime(messagingClient);

      final backendName = messagingClient.getUpdatesStorageBackendName();
      expect(backendName, 'rusqlite');

      final before = messagingClient.getHoleMetricsSnapshot();
      final messages = await messagingClient.getUserMessageHistory(
        userId: senderUserId.toString(),
        limit: 20,
      );
      final after = messagingClient.getHoleMetricsSnapshot();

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
        expect(hasHistoryInvalidated, isTrue);
        expect(hasDatabaseRebuilt, isTrue);
        expect(hasSyncCompleted, isTrue);
        // The smoke script parses this line as the App-facing proof artifact.
        // Keep the prefix stable.
        // ignore: avoid_print
        print(
          'flutter_real_backend_difference_too_long_listener_harness ok: '
          'peer_id=$senderUserId '
          'backend=$backendName '
          'hole_open_total=${after.holeOpenTotal} '
          'hole_close_total=${after.holeCloseTotal} '
          'history_fetch_total=${after.historyFetchTotal} '
          'events=${recoveryKinds.join(",")}',
        );
        return;
      }

      final recovered = messages
          .where((message) => message.content == expectedText)
          .toList();
      expect(
        recovered,
        isNotEmpty,
        reason:
            'returned=${messages.map((message) => message.content).toList()}',
      );

      expect(after.holeOpenTotal, greaterThan(before.holeOpenTotal));
      expect(after.holeCloseTotal, greaterThan(before.holeCloseTotal));
      expect(after.historyFetchTotal, before.historyFetchTotal);

      if (requireExplicitReconnect) {
        await client.shutdown();
        final reconnectedClient = newClient();
        await reconnectedClient.initialize();
        try {
          final reconnectedMessagingClient = reconnectedClient.messagingClient;
          await configureRuntime(reconnectedMessagingClient);
          final reconnectBefore = reconnectedMessagingClient
              .getHoleMetricsSnapshot();
          final messagesAfterReconnect = await reconnectedMessagingClient
              .getUserMessageHistory(
                userId: senderUserId.toString(),
                limit: 20,
              );
          final reconnectAfter = reconnectedMessagingClient
              .getHoleMetricsSnapshot();
          final recoveredAfterReconnect = messagesAfterReconnect
              .where((message) => message.content == expectedText)
              .toList();
          expect(
            recoveredAfterReconnect,
            isNotEmpty,
            reason:
                'returned=${messagesAfterReconnect.map((message) => message.content).toList()}',
          );
          expect(
            reconnectAfter.historyFetchTotal,
            reconnectBefore.historyFetchTotal,
          );
          // The smoke script parses this line as the App-facing proof artifact.
          // Keep the prefix stable.
          // ignore: avoid_print
          print(
            'flutter_real_backend_explicit_reconnect_harness ok: '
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
        } finally {
          await reconnectedClient.shutdown();
        }
        return;
      }

      // The smoke script parses this line as the App-facing proof artifact.
      // Keep the prefix stable.
      // ignore: avoid_print
      print(
        'flutter_real_backend_difference_harness ok: '
        'peer_id=$senderUserId '
        'message_id=${recovered.first.id} '
        'backend=$backendName '
        'hole_open_total=${after.holeOpenTotal} '
        'hole_hit_total=${after.holeHitTotal} '
        'hole_close_total=${after.holeCloseTotal} '
        'history_fetch_total=${after.historyFetchTotal} '
        'text=$expectedText',
      );
    } finally {
      await client.shutdown();
    }
  });
}
