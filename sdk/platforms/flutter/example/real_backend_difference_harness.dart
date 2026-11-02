import 'dart:io';

import 'package:mp_sdk_flutter/mp_sdk_flutter.dart';

String envRequired(String key) {
  final value = Platform.environment[key];
  if (value == null || value.trim().isEmpty) {
    throw StateError('missing required env var: $key');
  }
  return value;
}

int envInt(String key) => int.parse(envRequired(key));

const int userPeerType = 1;

Future<List<String>> waitForTooLongRecoveryKinds(
  List<SdkUpdateEvent> receivedEvents,
) async {
  for (var attempt = 0; attempt < 50; attempt++) {
    final recoveryKinds = receivedEvents
        .where((event) =>
            event.kind == SdkUpdateEvent.kindHistoryInvalidated ||
            event.kind == SdkUpdateEvent.kindDatabaseRebuilt ||
            event.kind == SdkUpdateEvent.kindSyncCompleted)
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
    final hasDatabaseRebuilt = receivedEvents
        .any((event) => event.kind == SdkUpdateEvent.kindDatabaseRebuilt);
    final hasSyncCompleted = receivedEvents
        .any((event) => event.kind == SdkUpdateEvent.kindSyncCompleted);
    if (hasHistoryInvalidated && hasDatabaseRebuilt && hasSyncCompleted) {
      return recoveryKinds;
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }

  return receivedEvents
      .where((event) =>
          event.kind == SdkUpdateEvent.kindHistoryInvalidated ||
          event.kind == SdkUpdateEvent.kindDatabaseRebuilt ||
          event.kind == SdkUpdateEvent.kindSyncCompleted)
      .map((event) => event.kind)
      .toList(growable: false);
}

Future<void> main() async {
  final mode = Platform.environment['SMOKE_MODE'] ?? 'offline_difference';
  final apiEndpoint = envRequired('FLUTTER_API_ENDPOINT');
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
  final requireExplicitReconnect = mode == 'explicit_reconnect';
  final requireTooLongListener = mode == 'offline_difference_too_long_listener';
  final requireModeration501 = mode == 'moderation_501';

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

    if (requireModeration501) {
      final channelId = int.tryParse(
              Platform.environment['MODERATION_CHANNEL_ID'] ?? '') ??
          7001;
      final channelAccessHash = int.tryParse(
              Platform.environment['MODERATION_CHANNEL_ACCESS_HASH'] ?? '') ??
          1;
      final messageId = int.tryParse(
              Platform.environment['MODERATION_MESSAGE_ID'] ?? '') ??
          1;
      await configureRuntime(messagingClient);

      Future<void> requireApi501(
        String operation,
        Future<void> Function() call,
      ) async {
        try {
          await call();
        } on ApiError catch (error) {
          if (error.apiCode != 501) {
            throw StateError(
              '$operation returned API ${error.apiCode}, expected 501: '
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
      stdout.writeln(
        'flutter_real_backend_moderation_501_harness ok: '
        'channel_id=$channelId message_id=$messageId',
      );
      return;
    }

    if (requireAppSend || requireDialogState) {
      final normalizedSenderAuthJson = senderAuthJson;
      if (normalizedSenderAuthJson == null ||
          normalizedSenderAuthJson.trim().isEmpty) {
        throw StateError('missing required env var: SENDER_AUTH_JSON');
      }
      final senderClient = SdkClient(
        SdkConfig(
          apiEndpoint: Platform.environment['FLUTTER_SENDER_API_ENDPOINT'] ??
              apiEndpoint,
          appId: appId,
          preferredStorageBackend: StorageBackendType.sqlite,
          storagePath: Platform.environment['SENDER_STORAGE_DIR'] ??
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
        if (backendName != 'rusqlite') {
          throw StateError(
              'expected rusqlite updates storage, got $backendName');
        }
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
        if (recovered.isEmpty) {
          throw StateError(
            'Flutter App-facing app_send did not recover sent text: '
            '$expectedText; returned='
            '${messages.map((message) => message.content).toList()}',
          );
        }
        if (after.historyFetchTotal != before.historyFetchTotal) {
          throw StateError(
            'Flutter App-facing app_send recovery should not call '
            'messages.getHistory: before=${before.historyFetchTotal} '
            'after=${after.historyFetchTotal}',
          );
        }
        if (requireDialogState) {
          final followup = messages
              .where((message) => message.content == '$expectedText-followup')
              .toList(growable: false);
          if (followup.isEmpty) {
            throw StateError(
              'Flutter App-facing dialog_state did not recover followup text: '
              '$expectedText-followup; returned='
              '${messages.map((message) => message.content).toList()}',
            );
          }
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
          if (unreadDialog.unreadCount < 2) {
            throw StateError(
              'Flutter App-facing dialog_state unreadCount did not reflect delivery: '
              'unread=${unreadDialog.unreadCount}',
            );
          }
          if (unreadDialog.topMessage != latestMessageId) {
            throw StateError(
              'Flutter App-facing dialog_state topMessage did not use latest message: '
              'top=${unreadDialog.topMessage} expected=$latestMessageId',
            );
          }

          await messagingClient.markAsRead(
            peerType: userPeerType,
            peerId: senderUserId,
            maxMessageId: latestMessageId,
          );
          await messagingClient.triggerUpdatesSyncOnce();
          final readDialog = await requireDialog('readHistory');
          if (readDialog.unreadCount != 0) {
            throw StateError(
              'Flutter App-facing dialog_state readHistory did not clear unreadCount: '
              'unread=${readDialog.unreadCount}',
            );
          }
          if (readDialog.readInboxMax < latestMessageId) {
            throw StateError(
              'Flutter App-facing dialog_state readHistory did not advance readInboxMax: '
              'read=${readDialog.readInboxMax} expected>=$latestMessageId',
            );
          }

          await messagingClient.deleteMessages(
            peerType: userPeerType,
            peerId: senderUserId,
            messageIds: [latestMessageId],
            revoke: false,
          );
          await messagingClient.triggerUpdatesSyncOnce();
          final deletedDialog = await requireDialog('deleteMessages');
          if (deletedDialog.topMessage != firstMessageId) {
            throw StateError(
              'Flutter App-facing dialog_state deleteMessages did not recompute topMessage: '
              'top=${deletedDialog.topMessage} expected=$firstMessageId',
            );
          }
          stdout.writeln(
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
        stdout.writeln(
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

    final receivedEvents = <SdkUpdateEvent>[];
    if (requireTooLongListener) {
      messagingClient.setUpdateListener(receivedEvents.add);
    }

    await configureRuntime(messagingClient);

    final backendName = messagingClient.getUpdatesStorageBackendName();
    if (backendName != 'rusqlite') {
      throw StateError('expected rusqlite updates storage, got $backendName');
    }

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
      final hasDatabaseRebuilt = receivedEvents
          .any((event) => event.kind == SdkUpdateEvent.kindDatabaseRebuilt);
      final hasSyncCompleted = receivedEvents
          .any((event) => event.kind == SdkUpdateEvent.kindSyncCompleted);
      if (!hasHistoryInvalidated || !hasDatabaseRebuilt || !hasSyncCompleted) {
        throw StateError(
          'Flutter App-facing listener did not receive complete tooLong recovery events: '
          'kinds=$recoveryKinds',
        );
      }
      stdout.writeln(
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

    final recovered =
        messages.where((message) => message.content == expectedText).toList();
    if (recovered.isEmpty) {
      throw StateError(
        'Flutter App-facing history did not contain expected text: '
        '$expectedText; returned='
        '${messages.map((message) => message.content).toList()}',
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
        'Flutter App-facing difference recovery should not call '
        'messages.getHistory: before=${before.historyFetchTotal} '
        'after=${after.historyFetchTotal}',
      );
    }

    if (requireExplicitReconnect) {
      await client.shutdown();
      final reconnectedClient = newClient();
      await reconnectedClient.initialize();
      try {
        final reconnectedMessagingClient = reconnectedClient.messagingClient;
        await configureRuntime(reconnectedMessagingClient);
        final reconnectBefore =
            reconnectedMessagingClient.getHoleMetricsSnapshot();
        final messagesAfterReconnect =
            await reconnectedMessagingClient.getUserMessageHistory(
          userId: senderUserId.toString(),
          limit: 20,
        );
        final reconnectAfter =
            reconnectedMessagingClient.getHoleMetricsSnapshot();
        final recoveredAfterReconnect = messagesAfterReconnect
            .where((message) => message.content == expectedText)
            .toList();
        if (recoveredAfterReconnect.isEmpty) {
          throw StateError(
            'Flutter App-facing history did not contain expected text after reconnect: '
            '$expectedText; returned='
            '${messagesAfterReconnect.map((message) => message.content).toList()}',
          );
        }
        if (reconnectAfter.historyFetchTotal !=
            reconnectBefore.historyFetchTotal) {
          throw StateError(
            'Flutter App-facing reconnect recovery should not call '
            'messages.getHistory: before=${reconnectBefore.historyFetchTotal} '
            'after=${reconnectAfter.historyFetchTotal}',
          );
        }
        stdout.writeln(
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

    stdout.writeln(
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
}
