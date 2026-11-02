/// Type definitions for the Owl SDK Flutter plugin
library mp_sdk_flutter.types;

import 'package:mp_sdk/mp_sdk.dart' as dart_sdk;

/// SDK storage backend preference for Flutter apps.
enum StorageBackendType {
  /// Let the native SDK choose its platform default.
  platformDefault,

  /// In-memory storage. State is lost when the process or page ends.
  memory,

  /// Native rusqlite or WASM sqlite-wasm, depending on platform.
  sqlite,

  /// WASM IndexedDB. Native builds treat this as unsupported.
  indexedDb;

  dart_sdk.StorageBackendType toDart() {
    switch (this) {
      case StorageBackendType.platformDefault:
        return dart_sdk.StorageBackendType.platformDefault;
      case StorageBackendType.memory:
        return dart_sdk.StorageBackendType.memory;
      case StorageBackendType.sqlite:
        return dart_sdk.StorageBackendType.sqlite;
      case StorageBackendType.indexedDb:
        return dart_sdk.StorageBackendType.indexedDb;
    }
  }
}

/// Represents a message in the messaging system
class Message {
  /// Unique message identifier
  final String id;

  /// Message content
  final String content;

  /// Sender identifier
  final String sender;

  /// Recipient identifier
  final String recipient;

  /// Message timestamp (milliseconds since epoch)
  final int timestamp;

  const Message({
    required this.id,
    required this.content,
    required this.sender,
    required this.recipient,
    required this.timestamp,
  });

  /// Create a Message from a map
  factory Message.fromMap(Map<String, dynamic> map) {
    return Message(
      id: map['id'] as String,
      content: map['content'] as String,
      sender: map['sender'] as String,
      recipient: map['recipient'] as String,
      timestamp: map['timestamp'] as int,
    );
  }

  factory Message.fromDart(dart_sdk.Message message) {
    return Message(
      id: message.id,
      content: message.content,
      sender: message.sender,
      recipient: message.recipient,
      timestamp: message.timestamp.millisecondsSinceEpoch,
    );
  }

  /// Convert this Message to a map
  Map<String, dynamic> toMap() {
    return {
      'id': id,
      'content': content,
      'sender': sender,
      'recipient': recipient,
      'timestamp': timestamp,
    };
  }

  /// Get the message timestamp as a DateTime
  DateTime get dateTime => DateTime.fromMillisecondsSinceEpoch(timestamp);

  @override
  String toString() {
    return 'Message(id: $id, content: $content, sender: $sender, recipient: $recipient, timestamp: $timestamp)';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is Message &&
        other.id == id &&
        other.content == content &&
        other.sender == sender &&
        other.recipient == recipient &&
        other.timestamp == timestamp;
  }

  @override
  int get hashCode {
    return Object.hash(id, content, sender, recipient, timestamp);
  }
}

/// Connection state for messaging
enum ConnectionState {
  /// Connected to the messaging service
  connected,

  /// Disconnected from the messaging service
  disconnected,

  /// Currently connecting to the messaging service
  connecting,

  /// Attempting to reconnect to the messaging service
  reconnecting;

  /// Create ConnectionState from string
  static ConnectionState fromString(String value) {
    switch (value.toLowerCase()) {
      case 'connected':
        return ConnectionState.connected;
      case 'disconnected':
        return ConnectionState.disconnected;
      case 'connecting':
        return ConnectionState.connecting;
      case 'reconnecting':
        return ConnectionState.reconnecting;
      default:
        throw ArgumentError('Unknown connection state: $value');
    }
  }

  /// Convert to string representation
  @override
  String toString() {
    switch (this) {
      case ConnectionState.connected:
        return 'connected';
      case ConnectionState.disconnected:
        return 'disconnected';
      case ConnectionState.connecting:
        return 'connecting';
      case ConnectionState.reconnecting:
        return 'reconnecting';
    }
  }
}

/// Progress callback for file operations
typedef ProgressCallback = void Function(int current, int total);

/// Message listener callback
typedef MessageListener = void Function(Message message);

/// Connection state listener callback
typedef ConnectionStateListener = void Function(ConnectionState state);

/// SDK update listener callback.
typedef SdkUpdateListener = void Function(SdkUpdateEvent event);

/// SDK update event delivered by the native runtime.
class SdkUpdateEvent {
  static const String kindDatabaseRebuilt = 'database_rebuilt';
  static const String kindHistoryInvalidated = 'history_invalidated';
  static const String kindEncryptedSessionGap = 'encrypted_session_gap';
  static const String kindSyncCompleted = 'sync_completed';
  static const String kindDialogUpdated = 'dialog_updated';

  final String kind;
  final String payloadJson;

  const SdkUpdateEvent({
    required this.kind,
    required this.payloadJson,
  });

  factory SdkUpdateEvent.fromDart(dart_sdk.SdkUpdateEvent event) {
    return SdkUpdateEvent(
      kind: event.kind,
      payloadJson: event.payloadJson,
    );
  }

  bool get isRecoveryEvent =>
      kind == kindDatabaseRebuilt ||
      kind == kindHistoryInvalidated ||
      kind == kindEncryptedSessionGap;

  SdkRecoveryEvent? decodeRecoveryEvent() {
    final event = dart_sdk.SdkUpdateEvent(
      kind: kind,
      payloadJson: payloadJson,
    ).decodeRecoveryEvent();
    if (event == null) {
      return null;
    }
    return SdkRecoveryEvent.fromDart(event);
  }

  SdkDialogUpdatedEvent? decodeDialogUpdatedEvent() {
    final event = dart_sdk.SdkUpdateEvent(
      kind: kind,
      payloadJson: payloadJson,
    ).decodeDialogUpdatedEvent();
    if (event == null) {
      return null;
    }
    return SdkDialogUpdatedEvent.fromDart(event);
  }
}

/// Typed local dialog snapshot emitted after a dialog-affecting update.
class SdkDialogUpdatedEvent {
  final int appId;
  final int peerType;
  final int peerId;
  final int topMessage;
  final int readInboxMax;
  final int readOutboxMax;
  final int unreadCount;
  final int unreadMentions;
  final int unreadReactions;
  final int pts;
  final int folderId;
  final int? ttlPeriod;
  final bool hasDraft;
  final int pinnedOrder;
  final bool isPinned;
  final bool isUnreadMark;
  final int? notifyMuteUntil;
  final int updatedAt;

  const SdkDialogUpdatedEvent({
    required this.appId,
    required this.peerType,
    required this.peerId,
    required this.topMessage,
    required this.readInboxMax,
    required this.readOutboxMax,
    required this.unreadCount,
    required this.unreadMentions,
    required this.unreadReactions,
    required this.pts,
    required this.folderId,
    required this.ttlPeriod,
    required this.hasDraft,
    required this.pinnedOrder,
    required this.isPinned,
    required this.isUnreadMark,
    required this.notifyMuteUntil,
    required this.updatedAt,
  });

  factory SdkDialogUpdatedEvent.fromDart(
    dart_sdk.SdkDialogUpdatedEvent event,
  ) {
    return SdkDialogUpdatedEvent(
      appId: event.appId,
      peerType: event.peerType,
      peerId: event.peerId,
      topMessage: event.topMessage,
      readInboxMax: event.readInboxMax,
      readOutboxMax: event.readOutboxMax,
      unreadCount: event.unreadCount,
      unreadMentions: event.unreadMentions,
      unreadReactions: event.unreadReactions,
      pts: event.pts,
      folderId: event.folderId,
      ttlPeriod: event.ttlPeriod,
      hasDraft: event.hasDraft,
      pinnedOrder: event.pinnedOrder,
      isPinned: event.isPinned,
      isUnreadMark: event.isUnreadMark,
      notifyMuteUntil: event.notifyMuteUntil,
      updatedAt: event.updatedAt,
    );
  }
}

/// Stable identifier for a local SDK dialog.
class SdkDialogId {
  final int appId;
  final String peerType;
  final int peerId;
  final String key;

  const SdkDialogId({
    required this.appId,
    required this.peerType,
    required this.peerId,
    required this.key,
  });

  factory SdkDialogId.fromDart(dart_sdk.SdkDialogId value) {
    return SdkDialogId(
      appId: value.appId,
      peerType: value.peerType,
      peerId: value.peerId,
      key: value.key,
    );
  }

  dart_sdk.SdkDialogId toDart() {
    return dart_sdk.SdkDialogId(
      appId: appId,
      peerType: peerType,
      peerId: peerId,
      key: key,
    );
  }

  Map<String, dynamic> toMap() => {
        'app_id': appId,
        'peer_type': peerType,
        'peer_id': peerId,
        'key': key,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is SdkDialogId &&
          other.appId == appId &&
          other.peerType == peerType &&
          other.peerId == peerId &&
          other.key == key;

  @override
  int get hashCode => Object.hash(appId, peerType, peerId, key);
}

/// Local SDK dialog summary used by Flutter conversation lists.
class SdkDialogSummary {
  final SdkDialogId dialogId;
  final int appId;
  final int peerType;
  final String peerTypeName;
  final int peerId;
  final int topMessage;
  final int readInboxMax;
  final int readOutboxMax;
  final int unreadCount;
  final int unreadMentions;
  final int unreadReactions;
  final int pts;
  final int folderId;
  final int? ttlPeriod;
  final bool hasDraft;
  final int pinnedOrder;
  final bool isPinned;
  final bool isUnreadMark;
  final int? notifyMuteUntil;
  final int updatedAt;

  const SdkDialogSummary({
    required this.dialogId,
    required this.appId,
    required this.peerType,
    required this.peerTypeName,
    required this.peerId,
    required this.topMessage,
    required this.readInboxMax,
    required this.readOutboxMax,
    required this.unreadCount,
    required this.unreadMentions,
    required this.unreadReactions,
    required this.pts,
    required this.folderId,
    required this.ttlPeriod,
    required this.hasDraft,
    required this.pinnedOrder,
    required this.isPinned,
    required this.isUnreadMark,
    required this.notifyMuteUntil,
    required this.updatedAt,
  });

  factory SdkDialogSummary.fromDart(dart_sdk.SdkDialogSummary value) {
    return SdkDialogSummary(
      dialogId: SdkDialogId.fromDart(value.dialogId),
      appId: value.appId,
      peerType: value.peerType,
      peerTypeName: value.peerTypeName,
      peerId: value.peerId,
      topMessage: value.topMessage,
      readInboxMax: value.readInboxMax,
      readOutboxMax: value.readOutboxMax,
      unreadCount: value.unreadCount,
      unreadMentions: value.unreadMentions,
      unreadReactions: value.unreadReactions,
      pts: value.pts,
      folderId: value.folderId,
      ttlPeriod: value.ttlPeriod,
      hasDraft: value.hasDraft,
      pinnedOrder: value.pinnedOrder,
      isPinned: value.isPinned,
      isUnreadMark: value.isUnreadMark,
      notifyMuteUntil: value.notifyMuteUntil,
      updatedAt: value.updatedAt,
    );
  }

  Map<String, dynamic> toMap() => {
        'dialog_id': dialogId.toMap(),
        'app_id': appId,
        'peer_type': peerType,
        'peer_type_name': peerTypeName,
        'peer_id': peerId,
        'top_message': topMessage,
        'read_inbox_max': readInboxMax,
        'read_outbox_max': readOutboxMax,
        'unread_count': unreadCount,
        'unread_mentions': unreadMentions,
        'unread_reactions': unreadReactions,
        'pts': pts,
        'folder_id': folderId,
        'ttl_period': ttlPeriod,
        'has_draft': hasDraft,
        'pinned_order': pinnedOrder,
        'is_pinned': isPinned,
        'is_unread_mark': isUnreadMark,
        'notify_mute_until': notifyMuteUntil,
        'updated_at': updatedAt,
      };
}

/// Page of local SDK dialog summaries.
class SdkDialogPage {
  final List<SdkDialogSummary> dialogs;
  final int folderId;
  final int limit;
  final int offset;
  final int? nextOffset;

  const SdkDialogPage({
    required this.dialogs,
    required this.folderId,
    required this.limit,
    required this.offset,
    required this.nextOffset,
  });

  factory SdkDialogPage.fromDart(dart_sdk.SdkDialogPage value) {
    return SdkDialogPage(
      dialogs:
          value.dialogs.map(SdkDialogSummary.fromDart).toList(growable: false),
      folderId: value.folderId,
      limit: value.limit,
      offset: value.offset,
      nextOffset: value.nextOffset,
    );
  }

  Map<String, dynamic> toMap() => {
        'dialogs': dialogs.map((dialog) => dialog.toMap()).toList(),
        'folder_id': folderId,
        'limit': limit,
        'offset': offset,
        'next_offset': nextOffset,
      };
}

/// Base class for typed SDK recovery events.
sealed class SdkRecoveryEvent {
  const SdkRecoveryEvent();

  factory SdkRecoveryEvent.fromDart(dart_sdk.SdkRecoveryEvent event) {
    if (event is dart_sdk.SdkDatabaseRebuiltEvent) {
      return const SdkDatabaseRebuiltEvent();
    }
    if (event is dart_sdk.SdkHistoryInvalidatedEvent) {
      return SdkHistoryInvalidatedEvent(
        peerType: event.peerType,
        peerId: event.peerId,
        minId: event.minId,
        maxId: event.maxId,
        reason: event.reason,
      );
    }
    if (event is dart_sdk.SdkEncryptedSessionGapEvent) {
      return SdkEncryptedSessionGapEvent(
        chatId: event.chatId,
        fromQts: event.fromQts,
        toQts: event.toQts,
        reason: event.reason,
      );
    }
    throw ArgumentError(
        'unsupported recovery event type: ${event.runtimeType}');
  }
}

/// Native SDK rebuilt local history/database after an invalidation.
class SdkDatabaseRebuiltEvent extends SdkRecoveryEvent {
  const SdkDatabaseRebuiltEvent();
}

/// Native SDK invalidated a normal conversation history range.
class SdkHistoryInvalidatedEvent extends SdkRecoveryEvent {
  final int peerType;
  final int peerId;
  final int minId;
  final int maxId;
  final String reason;

  const SdkHistoryInvalidatedEvent({
    required this.peerType,
    required this.peerId,
    required this.minId,
    required this.maxId,
    required this.reason,
  });
}

/// Native SDK detected an encrypted-session QTS gap.
class SdkEncryptedSessionGapEvent extends SdkRecoveryEvent {
  final int chatId;
  final int fromQts;
  final int toQts;
  final String reason;

  const SdkEncryptedSessionGapEvent({
    required this.chatId,
    required this.fromQts,
    required this.toQts,
    required this.reason,
  });
}

/// SDK hole-aware message history metrics.
class HoleMetricsSnapshot {
  final int holeOpenTotal;
  final int holeHitTotal;
  final int holeCloseTotal;
  final int historyFetchTotal;

  const HoleMetricsSnapshot({
    required this.holeOpenTotal,
    required this.holeHitTotal,
    required this.holeCloseTotal,
    required this.historyFetchTotal,
  });

  const HoleMetricsSnapshot.zero()
      : holeOpenTotal = 0,
        holeHitTotal = 0,
        holeCloseTotal = 0,
        historyFetchTotal = 0;

  factory HoleMetricsSnapshot.fromMap(Map<String, dynamic> map) {
    int readCounter(String snakeName, String camelName) {
      final value = map[snakeName] ?? map[camelName];
      if (value is num) {
        return value.toInt();
      }
      return 0;
    }

    return HoleMetricsSnapshot(
      holeOpenTotal: readCounter('hole_open_total', 'holeOpenTotal'),
      holeHitTotal: readCounter('hole_hit_total', 'holeHitTotal'),
      holeCloseTotal: readCounter('hole_close_total', 'holeCloseTotal'),
      historyFetchTotal:
          readCounter('history_fetch_total', 'historyFetchTotal'),
    );
  }

  factory HoleMetricsSnapshot.fromDart(dart_sdk.HoleMetricsSnapshot snapshot) {
    return HoleMetricsSnapshot(
      holeOpenTotal: snapshot.holeOpenTotal,
      holeHitTotal: snapshot.holeHitTotal,
      holeCloseTotal: snapshot.holeCloseTotal,
      historyFetchTotal: snapshot.historyFetchTotal,
    );
  }

  Map<String, dynamic> toMap() => {
        'hole_open_total': holeOpenTotal,
        'hole_hit_total': holeHitTotal,
        'hole_close_total': holeCloseTotal,
        'history_fetch_total': historyFetchTotal,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is HoleMetricsSnapshot &&
          other.holeOpenTotal == holeOpenTotal &&
          other.holeHitTotal == holeHitTotal &&
          other.holeCloseTotal == holeCloseTotal &&
          other.historyFetchTotal == historyFetchTotal;

  @override
  int get hashCode => Object.hash(
        holeOpenTotal,
        holeHitTotal,
        holeCloseTotal,
        historyFetchTotal,
      );
}

/// SDK E2EE/QTS sync metrics.
class E2eeMetricsSnapshot {
  final int e2eeSyncBatchTotal;
  final int e2eeSyncRollbackTotal;
  final int decryptFailureTotal;

  const E2eeMetricsSnapshot({
    required this.e2eeSyncBatchTotal,
    required this.e2eeSyncRollbackTotal,
    required this.decryptFailureTotal,
  });

  const E2eeMetricsSnapshot.zero()
      : e2eeSyncBatchTotal = 0,
        e2eeSyncRollbackTotal = 0,
        decryptFailureTotal = 0;

  factory E2eeMetricsSnapshot.fromMap(Map<String, dynamic> map) {
    int readCounter(String snakeName, String camelName) {
      final value = map[snakeName] ?? map[camelName];
      if (value is num) {
        return value.toInt();
      }
      return 0;
    }

    return E2eeMetricsSnapshot(
      e2eeSyncBatchTotal:
          readCounter('e2ee_sync_batch_total', 'e2eeSyncBatchTotal'),
      e2eeSyncRollbackTotal:
          readCounter('e2ee_sync_rollback_total', 'e2eeSyncRollbackTotal'),
      decryptFailureTotal:
          readCounter('decrypt_failure_total', 'decryptFailureTotal'),
    );
  }

  factory E2eeMetricsSnapshot.fromDart(dart_sdk.E2eeMetricsSnapshot snapshot) {
    return E2eeMetricsSnapshot(
      e2eeSyncBatchTotal: snapshot.e2eeSyncBatchTotal,
      e2eeSyncRollbackTotal: snapshot.e2eeSyncRollbackTotal,
      decryptFailureTotal: snapshot.decryptFailureTotal,
    );
  }

  Map<String, dynamic> toMap() => {
        'e2ee_sync_batch_total': e2eeSyncBatchTotal,
        'e2ee_sync_rollback_total': e2eeSyncRollbackTotal,
        'decrypt_failure_total': decryptFailureTotal,
      };

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is E2eeMetricsSnapshot &&
          other.e2eeSyncBatchTotal == e2eeSyncBatchTotal &&
          other.e2eeSyncRollbackTotal == e2eeSyncRollbackTotal &&
          other.decryptFailureTotal == decryptFailureTotal;

  @override
  int get hashCode => Object.hash(
        e2eeSyncBatchTotal,
        e2eeSyncRollbackTotal,
        decryptFailureTotal,
      );
}

/// Platform information
class PlatformInfo {
  /// Platform name (android, ios, macos, windows, linux)
  final String platform;

  /// SDK version
  final String sdkVersion;

  /// Platform version
  final String platformVersion;

  /// Whether the native library is loaded
  final bool isNativeLibraryLoaded;

  const PlatformInfo({
    required this.platform,
    required this.sdkVersion,
    required this.platformVersion,
    required this.isNativeLibraryLoaded,
  });

  /// Create PlatformInfo from a map
  factory PlatformInfo.fromMap(Map<String, dynamic> map) {
    return PlatformInfo(
      platform: map['platform'] as String,
      sdkVersion: map['sdkVersion'] as String,
      platformVersion: map['platformVersion'] as String,
      isNativeLibraryLoaded: map['isNativeLibraryLoaded'] as bool,
    );
  }

  /// Convert this PlatformInfo to a map
  Map<String, dynamic> toMap() {
    return {
      'platform': platform,
      'sdkVersion': sdkVersion,
      'platformVersion': platformVersion,
      'isNativeLibraryLoaded': isNativeLibraryLoaded,
    };
  }

  @override
  String toString() {
    return 'PlatformInfo(platform: $platform, sdkVersion: $sdkVersion, platformVersion: $platformVersion, isNativeLibraryLoaded: $isNativeLibraryLoaded)';
  }

  @override
  bool operator ==(Object other) {
    if (identical(this, other)) return true;
    return other is PlatformInfo &&
        other.platform == platform &&
        other.sdkVersion == sdkVersion &&
        other.platformVersion == platformVersion &&
        other.isNativeLibraryLoaded == isNativeLibraryLoaded;
  }

  @override
  int get hashCode {
    return Object.hash(
        platform, sdkVersion, platformVersion, isNativeLibraryLoaded);
  }
}
