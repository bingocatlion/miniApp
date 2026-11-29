// ignore_for_file: deprecated_member_use_from_same_package

import 'dart:io';

import 'package:test/test.dart';
import 'package:mp_sdk/src/auth_manager_mock.dart' as auth_mock;
import 'package:mp_sdk/src/file_manager_mock.dart' as file_mock;
import 'package:mp_sdk/src/messaging_client_mock.dart' as messaging_mock;
import 'package:mp_sdk/src/messaging.dart' as messaging;
import 'package:mp_sdk/src/sdk_client_mock.dart' as sdk_mock;
import 'package:mp_sdk/mp_sdk.dart' as sdk;

void main() {
  group('production package entrypoint', () {
    test('exports the FFI-backed SDK client API surface', () {
      expect(sdk.SdkClient, isNotNull);
      expect(sdk.SdkClientFactory, isNotNull);
      expect(sdk.AuthManager, isNotNull);
      expect(sdk.FileClient, isNotNull);
      expect(sdk.FileManager, isNotNull);
      expect(sdk.MessagingClient, isNotNull);
      expect(sdk.HoleMetricsSnapshot, isNotNull);
      expect(sdk.E2eeMetricsSnapshot, isNotNull);
      expect(sdk.SdkDialogId, isNotNull);
      expect(sdk.SdkDialogSummary, isNotNull);
      expect(sdk.SdkDialogPage, isNotNull);
      expect(sdk.SdkRecoveryEvent, isNotNull);
      expect(sdk.SdkHistoryInvalidatedEvent, isNotNull);
      expect(sdk.SdkEncryptedSessionGapEvent, isNotNull);
      expect(sdk.SdkDialogUpdatedEvent, isNotNull);
      expect(sdk.ProductSdkFacade, isNotNull);
      expect(sdk.ProductFacadeCapabilities, isNotNull);
      expect(sdk.ProductCapabilityGap, isNotNull);
      expect(sdk.ProductCapabilitySummary, isNotNull);
      expect(sdk.ProductFeedMediaFacade, isNotNull);
      expect(sdk.ProductPrivateMessagesFacade, isNotNull);
      expect(sdk.ProductGroupMessagesFacade, isNotNull);
      expect(sdk.ProductChannelMessagesFacade, isNotNull);
    });

    test('product facade capabilities expose limited native Dart domains', () {
      final capabilities = sdk.ProductFacadeCapabilities.nativeDart();

      expect(capabilities.isAvailable('auth'), isTrue);
      expect(capabilities.isAvailable('files'), isTrue);
      expect(capabilities.isAvailable('messaging'), isTrue);
      expect(capabilities.isAvailable('updates'), isTrue);
      expect(capabilities.isAvailable('app_kv'), isTrue);
      expect(capabilities.isAvailable('e2ee'), isTrue);
      expect(capabilities.find('updates')!.entrypoints,
          contains('SdkUpdateEvent.decodeRecoveryEvent'));
      expect(capabilities.find('messaging')!.entrypoints,
          contains('MessagingClient.getUserMessageHistory'));

      for (final domain in ['groups', 'channels']) {
        final capability = capabilities.find(domain);
        expect(capability, isNotNull);
        expect(capability!.status, sdk.ProductCapabilityStatus.limited);
        expect(capability.isUsable, isTrue);
        expect(capability.isAvailable, isFalse);
        expect(capability.entrypoints, isNotEmpty);
        expect(capability.reason, contains('peer history'));
      }

      final feedCapability = capabilities.find('feed');
      expect(feedCapability, isNotNull);
      expect(feedCapability!.status, sdk.ProductCapabilityStatus.limited);
      expect(feedCapability.isUsable, isTrue);
      expect(feedCapability.isAvailable, isFalse);
      expect(feedCapability.entrypoints,
          contains('ProductSdkFacade.feedMedia.sendToChannel'));

      for (final domain in ['matchmaking', 'contacts']) {
        final capability = capabilities.find(domain);
        expect(capability, isNotNull);
        expect(capability!.status, sdk.ProductCapabilityStatus.unsupported);
        expect(capability.isUsable, isFalse);
        expect(capability.reason, contains('Native Dart C ABI'));
      }

      expect(capabilities.limitedDomains,
          containsAll(['groups', 'channels', 'feed']));
      expect(capabilities.unsupportedDomains, isNot(contains('feed')));
      expect(capabilities.unsupportedDomains, isNot(contains('groups')));
      expect(capabilities.toJson(), isNotEmpty);
      expect(capabilities.gaps.map((gap) => gap.domain),
          containsAll(['groups', 'channels', 'feed']));
      expect(capabilities.gapsToJson(), isNotEmpty);
      expect(capabilities.summary.available, 6);
      expect(capabilities.summary.limited, 3);
      expect(capabilities.summary.unsupported, 2);
      expect(capabilities.summary.total, 11);
      expect(capabilities.summary.hasBlockingGaps, isTrue);
      expect(capabilities.summary.toJson()['has_blocking_gaps'], isTrue);
    });

    test('product facade gaps expose actionable next steps', () {
      final capabilities = sdk.ProductFacadeCapabilities.nativeDart();
      final groupsGap =
          capabilities.gaps.firstWhere((gap) => gap.domain == 'groups');
      final feedGap =
          capabilities.gaps.firstWhere((gap) => gap.domain == 'feed');

      expect(groupsGap.status, sdk.ProductCapabilityStatus.limited);
      expect(groupsGap.entrypoints,
          contains('ProductSdkFacade.groupMessages.getHistory'));
      expect(groupsGap.reason, contains('peer history'));
      expect(groupsGap.nextAction, contains('membership'));

      expect(feedGap.status, sdk.ProductCapabilityStatus.limited);
      expect(feedGap.entrypoints,
          contains('ProductSdkFacade.feedMedia.sendToChannel'));
      expect(feedGap.reason, contains('feed media'));
      expect(feedGap.nextAction, contains('review'));
      expect(feedGap.category, 'product_facade_gap');
      expect(feedGap.priority, 'P1');
      expect(feedGap.verification, contains('Backend E2E'));
      expect(feedGap.toJson()['next_action'], feedGap.nextAction);
      expect(feedGap.toJson()['category'], feedGap.category);
    });

    test(
        'product facade capability gate accepts limited domains only as usable',
        () {
      final capabilities = sdk.ProductFacadeCapabilities.nativeDart();

      expect(capabilities.isUsable('groups'), isTrue);
      expect(capabilities.isUsable('channels'), isTrue);
      expect(capabilities.isAvailable('groups'), isFalse);
      expect(capabilities.isAvailable('channels'), isFalse);
      expect(capabilities.isUsable('feed'), isTrue);
      expect(capabilities.find(' GROUPS ')!.domain, 'groups');
      expect(capabilities.find('missing'), isNull);
      expect(capabilities.requireUsable('groups').status,
          sdk.ProductCapabilityStatus.limited);
      expect(capabilities.requireAvailable('messaging').domain, 'messaging');
      expect(() => capabilities.requireAvailable('groups'),
          throwsUnsupportedError);
      expect(capabilities.requireUsable('feed').status,
          sdk.ProductCapabilityStatus.limited);
      expect(
          () => capabilities.requireAvailable('feed'), throwsUnsupportedError);
      expect(
          () => capabilities.requireUsable('missing'), throwsUnsupportedError);
    });

    test('private, group, and channel history facades expose stable scopes',
        () {
      expect(sdk.ProductPrivateMessagesFacade.conversationId(' 1001 '), '1001');
      expect(sdk.ProductGroupMessagesFacade.conversationId(' group-1 '),
          'group:group-1');
      expect(sdk.ProductChannelMessagesFacade.conversationId(' channel-1 '),
          'channel:channel-1');
      expect(() => sdk.ProductPrivateMessagesFacade.conversationId('   '),
          throwsArgumentError);
      expect(() => sdk.ProductGroupMessagesFacade.conversationId('   '),
          throwsArgumentError);
      expect(() => sdk.ProductChannelMessagesFacade.conversationId('   '),
          throwsArgumentError);
    });

    test('feed media facade validates stable channel inputs', () {
      expect(sdk.ProductFeedMediaFacade.normalizeFeedId(' feed-1 '), 'feed-1');
      expect(() => sdk.ProductFeedMediaFacade.normalizeFeedId('   '),
          throwsArgumentError);
      expect(
        () => sdk.ProductFeedMediaFacade.validateChannelTarget(
          channelId: 0,
          channelAccessHash: 1,
        ),
        throwsArgumentError,
      );
      expect(
        () => sdk.ProductFeedMediaFacade.validateChannelTarget(
          channelId: 1,
          channelAccessHash: 0,
        ),
        throwsArgumentError,
      );
      expect(
        () => sdk.ProductFeedMediaFacade.validateSourceRef(
          sourceChannelId: 1,
        ),
        throwsArgumentError,
      );
    });

    test('messaging history exposes native JSON backed API surface', () {
      final messagingSource = _readPackageSource('lib/src/messaging.dart');
      final nativeBindingsSource = _readPackageSource('lib/src/bindings.dart');
      final message = messaging.Message.fromJson({
        'id': 'm-1',
        'content': 'hello',
        'sender': '1001',
        'recipient': '1002',
        'timestamp': 1700000000000,
      });

      expect(message.id, 'm-1');
      expect(message.content, 'hello');
      expect(message.sender, '1001');
      expect(message.recipient, '1002');
      expect(message.timestamp.millisecondsSinceEpoch, 1700000000000);
      expect(messagingSource, contains('configureProtocolRuntimeWithStorage'));
      expect(messagingSource, contains('getUpdatesStorageBackendName'));
      expect(messagingSource, contains('getHoleMetricsSnapshot'));
      expect(messagingSource, contains('HoleMetricsSnapshot'));
      expect(messagingSource, contains('getLocalDialogsPage'));
      expect(messagingSource, contains('getLocalDialog'));
      expect(messagingSource, contains('getLocalDialogById'));
      expect(messagingSource, contains('SdkDialogPage'));
      expect(messagingSource, contains('getE2eeMetricsSnapshot'));
      expect(messagingSource, contains('E2eeMetricsSnapshot'));
      expect(
        nativeBindingsSource,
        contains(
          'mp_sdk_ffi_messaging_client_configure_protocol_runtime_with_storage',
        ),
      );
      expect(
        nativeBindingsSource,
        contains(
          'mp_sdk_ffi_messaging_client_get_updates_storage_backend_name',
        ),
      );
      expect(
        nativeBindingsSource,
        contains(
          'mp_sdk_ffi_messaging_client_get_hole_metrics_snapshot_json',
        ),
      );
      expect(
        nativeBindingsSource,
        contains(
          'mp_sdk_ffi_messaging_client_get_e2ee_metrics_snapshot_json',
        ),
      );
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_messaging_client_get_dialogs_page_json'),
      );
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_messaging_client_get_dialog_json'),
      );
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_messaging_client_get_dialog_by_id_json'),
      );
    });

    test('dialog page models decode native local dialog summaries', () {
      final page = sdk.SdkDialogPage.fromJson({
        'folder_id': 0,
        'limit': 20,
        'offset': 0,
        'next_offset': 20,
        'dialogs': [
          {
            'dialog_id': {
              'app_id': 2026,
              'peer_type': 'user',
              'peer_id': 8808,
              'key': '2026:user:8808',
            },
            'app_id': 2026,
            'peer_type': 1,
            'peer_type_name': 'user',
            'peer_id': 8808,
            'folder_id': 0,
            'top_message': 345,
            'updated_at': 1770000010,
            'unread_count': 4,
            'unread_mentions': 1,
            'unread_reactions': 2,
            'is_pinned': true,
            'is_unread_mark': false,
            'has_draft': true,
            'pinned_order': 7,
            'read_inbox_max': 300,
            'read_outbox_max': 0,
            'pts': 91,
            'ttl_period': null,
            'notify_mute_until': 123456,
          }
        ],
      });

      expect(page.folderId, 0);
      expect(page.limit, 20);
      expect(page.offset, 0);
      expect(page.nextOffset, 20);
      expect(page.dialogs, hasLength(1));
      final dialog = page.dialogs.single;
      expect(
          dialog.dialogId,
          const sdk.SdkDialogId(
            appId: 2026,
            peerType: 'user',
            peerId: 8808,
            key: '2026:user:8808',
          ));
      expect(dialog.appId, 2026);
      expect(dialog.peerType, 1);
      expect(dialog.peerTypeName, 'user');
      expect(dialog.unreadCount, 4);
      expect(dialog.unreadMentions, 1);
      expect(dialog.unreadReactions, 2);
      expect(dialog.isPinned, isTrue);
      expect(dialog.hasDraft, isTrue);
      expect(dialog.toJson()['dialog_id'], {
        'app_id': 2026,
        'peer_type': 'user',
        'peer_id': 8808,
        'key': '2026:user:8808',
      });
    });

    test('update event decodes structured native payloads', () {
      const emptyPayload = sdk.SdkUpdateEvent(
        kind: 'sdk_ready',
        payloadJson: '',
      );
      expect(emptyPayload.decodePayload(), isNull);

      const event = sdk.SdkUpdateEvent(
        kind: 'sync_progress',
        payloadJson: '{"kind":"sync_progress","current":3,"total":9}',
      );
      final payload = event.decodePayload() as Map<String, dynamic>;

      expect(payload['kind'], 'sync_progress');
      expect(payload['current'], 3);
      expect(payload['total'], 9);

      const historyInvalidated = sdk.SdkUpdateEvent(
        kind: 'history_invalidated',
        payloadJson:
            '{"kind":"history_invalidated","peer_type":1,"peer_id":9001,"min_id":10,"max_id":99,"reason":"local_history_rebuilt"}',
      );
      final historyPayload =
          historyInvalidated.decodePayload() as Map<String, dynamic>;
      expect(historyPayload['kind'], 'history_invalidated');
      expect(historyPayload['peer_id'], 9001);
      expect(historyPayload['reason'], 'local_history_rebuilt');
      final typedHistory = historyInvalidated.decodeRecoveryEvent()
          as sdk.SdkHistoryInvalidatedEvent;
      expect(historyInvalidated.isRecoveryEvent, isTrue);
      expect(typedHistory.peerType, 1);
      expect(typedHistory.peerId, 9001);
      expect(typedHistory.minId, 10);
      expect(typedHistory.maxId, 99);
      expect(typedHistory.reason, 'local_history_rebuilt');

      const encryptedSessionGap = sdk.SdkUpdateEvent(
        kind: 'encrypted_session_gap',
        payloadJson:
            '{"kind":"encrypted_session_gap","chat_id":7001,"from_qts":40,"to_qts":45,"reason":"qts_gap_detected"}',
      );
      final encryptedPayload =
          encryptedSessionGap.decodePayload() as Map<String, dynamic>;
      expect(encryptedPayload['kind'], 'encrypted_session_gap');
      expect(encryptedPayload['chat_id'], 7001);
      expect(encryptedPayload['to_qts'], 45);
      final typedGap = encryptedSessionGap.decodeRecoveryEvent()
          as sdk.SdkEncryptedSessionGapEvent;
      expect(encryptedSessionGap.isRecoveryEvent, isTrue);
      expect(typedGap.chatId, 7001);
      expect(typedGap.fromQts, 40);
      expect(typedGap.toQts, 45);
      expect(typedGap.reason, 'qts_gap_detected');

      const normalEvent = sdk.SdkUpdateEvent(
        kind: 'sync_progress',
        payloadJson: '{"kind":"sync_progress","current":1,"total":2}',
      );
      expect(normalEvent.isRecoveryEvent, isFalse);
      expect(normalEvent.decodeRecoveryEvent(), isNull);
    });

    test('dialog update event decodes local dialog snapshot payloads', () {
      const event = sdk.SdkUpdateEvent(
        kind: sdk.SdkUpdateEvent.kindDialogUpdated,
        payloadJson:
            '{"kind":"dialog_updated","dialog":{"app_id":2026,"peer_type":2,"peer_id":9909,"top_message":456,"read_inbox_max":400,"read_outbox_max":0,"unread_count":3,"unread_mentions":1,"unread_reactions":2,"pts":88,"folder_id":5,"ttl_period":60,"has_draft":true,"pinned_order":7,"is_pinned":true,"is_unread_mark":false,"notify_mute_until":123456,"updated_at":1770000000}}',
      );

      final payload = event.decodePayload() as Map<String, dynamic>;
      expect(payload['kind'], sdk.SdkUpdateEvent.kindDialogUpdated);
      final dialog = event.decodeDialogUpdatedEvent();

      expect(dialog, isNotNull);
      expect(dialog!.appId, 2026);
      expect(dialog.peerType, 2);
      expect(dialog.peerId, 9909);
      expect(dialog.topMessage, 456);
      expect(dialog.readInboxMax, 400);
      expect(dialog.unreadCount, 3);
      expect(dialog.unreadMentions, 1);
      expect(dialog.unreadReactions, 2);
      expect(dialog.pts, 88);
      expect(dialog.folderId, 5);
      expect(dialog.ttlPeriod, 60);
      expect(dialog.hasDraft, isTrue);
      expect(dialog.pinnedOrder, 7);
      expect(dialog.isPinned, isTrue);
      expect(dialog.isUnreadMark, isFalse);
      expect(dialog.notifyMuteUntil, 123456);
      expect(dialog.updatedAt, 1770000000);
      expect(event.isRecoveryEvent, isFalse);
      expect(event.decodeRecoveryEvent(), isNull);
    });

    test('app update listener can branch on typed recovery events', () {
      final events = <sdk.SdkUpdateEvent>[
        const sdk.SdkUpdateEvent(
          kind: 'history_invalidated',
          payloadJson:
              '{"kind":"history_invalidated","peer_type":2,"peer_id":42,"min_id":1,"max_id":10,"reason":"updates_too_long_rebuild"}',
        ),
        const sdk.SdkUpdateEvent(
          kind: 'encrypted_session_gap',
          payloadJson:
              '{"kind":"encrypted_session_gap","chat_id":77,"from_qts":5,"to_qts":8,"reason":"qts_slice"}',
        ),
      ];

      final recoveryEvents =
          events.map((event) => event.decodeRecoveryEvent()).nonNulls.toList();

      expect(recoveryEvents, hasLength(2));
      expect(recoveryEvents.first, isA<sdk.SdkHistoryInvalidatedEvent>());
      expect(recoveryEvents.last, isA<sdk.SdkEncryptedSessionGapEvent>());
      expect(recoveryEvents.map((event) => event.reason),
          containsAll(['updates_too_long_rebuild', 'qts_slice']));
    });

    test('p2p mailbox sync API is wired through Dart and native bindings', () {
      final sdkClientSource = _readPackageSource('lib/src/sdk_client.dart');
      final nativeBindingsSource = _readPackageSource('lib/src/bindings.dart');
      final nativeHeaderSource = _readPackageSource('lib/src/mp_sdk_ffi.h');

      expect(sdk.P2pMailboxSyncSummary.fromJson, isNotNull);
      expect(sdkClientSource, contains('syncP2pMailboxOnce'));
      expect(sdkClientSource, contains('syncP2pMailboxOnceJson'));
      expect(sdkClientSource, contains('triggerUpdatesSyncOnce'));
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_client_sync_p2p_mailbox_once_json_async'),
      );
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_client_trigger_updates_sync_once_async'),
      );
      expect(sdkClientSource, contains('recordP2pCallMediaCommandsJson'));
      expect(
        nativeBindingsSource,
        contains('mp_sdk_ffi_record_p2p_call_media_commands_json'),
      );
      expect(
        nativeHeaderSource,
        contains('mp_sdk_ffi_record_p2p_call_media_commands_json'),
      );
    });

    test('production examples use scoped hole-aware history entrypoints', () {
      const productionExampleFiles = [
        'example/comprehensive_example.dart',
        'example/enhanced_ffi_example.dart',
        'example/lib/flutter_example.dart',
        'example/README.md',
        'example/validate_example.dart',
        '../platforms/flutter/README.md',
      ];

      for (final relativePath in productionExampleFiles) {
        final source = _readPackageSource(relativePath);
        expect(
          source,
          anyOf(
            contains('getUserMessageHistory'),
            contains('privateMessages.getHistory'),
          ),
          reason:
              '$relativePath must guide apps through scoped hole-aware history.',
        );
        expect(
          source,
          isNot(contains('getMessageHistory(limit:')),
          reason:
              '$relativePath must not show the raw unscoped history facade.',
        );
      }
    });

    test('deprecated mock libraries fail closed when deep-imported', () {
      const config = sdk.SdkConfig(apiEndpoint: 'https://api.example.test');

      expect(() => sdk_mock.SdkClient(config), throwsUnsupportedError);
      expect(() => auth_mock.AuthManager(config), throwsUnsupportedError);
      expect(() => file_mock.FileManager(config), throwsUnsupportedError);
      expect(
          () => messaging_mock.MessagingClient(config), throwsUnsupportedError);
      expect(sdk_mock.SdkClient.getVersion(), isNull);
      expect(sdk_mock.SdkClient.getGitSha(), isNull);
    });
  });
}

String _readPackageSource(String relativePath) {
  return File(relativePath).readAsStringSync();
}
