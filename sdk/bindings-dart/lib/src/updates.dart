import 'dart:convert';

/// SDK update event emitted by the native Updates runtime.
class SdkUpdateEvent {
  static const String kindDatabaseRebuilt = 'database_rebuilt';
  static const String kindHistoryInvalidated = 'history_invalidated';
  static const String kindEncryptedSessionGap = 'encrypted_session_gap';
  static const String kindSyncCompleted = 'sync_completed';
  static const String kindDialogUpdated = 'dialog_updated';

  /// Native update kind, for example `new_message` or `sync_completed`.
  final String kind;

  /// Raw JSON payload emitted by native code.
  final String payloadJson;

  const SdkUpdateEvent({
    required this.kind,
    required this.payloadJson,
  });

  /// Decode [payloadJson] when native code provides a structured payload.
  dynamic decodePayload() =>
      payloadJson.isEmpty ? null : jsonDecode(payloadJson);

  /// Whether this event tells the app to refresh local recovery state.
  bool get isRecoveryEvent =>
      kind == kindDatabaseRebuilt ||
      kind == kindHistoryInvalidated ||
      kind == kindEncryptedSessionGap;

  /// Decode this event as a typed recovery event when possible.
  SdkRecoveryEvent? decodeRecoveryEvent() {
    final decoded = decodePayload();
    if (decoded is! Map<String, dynamic>) {
      return null;
    }

    switch (kind) {
      case kindDatabaseRebuilt:
        return SdkDatabaseRebuiltEvent.fromJson(decoded);
      case kindHistoryInvalidated:
        return SdkHistoryInvalidatedEvent.fromJson(decoded);
      case kindEncryptedSessionGap:
        return SdkEncryptedSessionGapEvent.fromJson(decoded);
      default:
        return null;
    }
  }

  /// Decode this event as a typed dialog update event when possible.
  SdkDialogUpdatedEvent? decodeDialogUpdatedEvent() {
    if (kind != kindDialogUpdated) {
      return null;
    }
    final decoded = decodePayload();
    if (decoded is! Map<String, dynamic>) {
      return null;
    }
    final dialog = decoded['dialog'];
    if (dialog is! Map<String, dynamic>) {
      return null;
    }
    return SdkDialogUpdatedEvent.fromJson(dialog);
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

  factory SdkDialogUpdatedEvent.fromJson(Map<String, dynamic> json) {
    return SdkDialogUpdatedEvent(
      appId: _readInt(json, 'app_id'),
      peerType: _readInt(json, 'peer_type'),
      peerId: _readInt(json, 'peer_id'),
      topMessage: _readInt(json, 'top_message'),
      readInboxMax: _readInt(json, 'read_inbox_max'),
      readOutboxMax: _readInt(json, 'read_outbox_max'),
      unreadCount: _readInt(json, 'unread_count'),
      unreadMentions: _readInt(json, 'unread_mentions'),
      unreadReactions: _readInt(json, 'unread_reactions'),
      pts: _readInt(json, 'pts'),
      folderId: _readInt(json, 'folder_id'),
      ttlPeriod: _readOptionalInt(json, 'ttl_period'),
      hasDraft: _readBool(json, 'has_draft'),
      pinnedOrder: _readInt(json, 'pinned_order'),
      isPinned: _readBool(json, 'is_pinned'),
      isUnreadMark: _readBool(json, 'is_unread_mark'),
      notifyMuteUntil: _readOptionalInt(json, 'notify_mute_until'),
      updatedAt: _readInt(json, 'updated_at'),
    );
  }
}

/// Typed SDK recovery event payload for app-level listeners.
sealed class SdkRecoveryEvent {
  final String kind;
  final String reason;

  const SdkRecoveryEvent({
    required this.kind,
    required this.reason,
  });
}

/// Native database rebuild notification.
class SdkDatabaseRebuiltEvent extends SdkRecoveryEvent {
  const SdkDatabaseRebuiltEvent({
    required super.reason,
  }) : super(
          kind: SdkUpdateEvent.kindDatabaseRebuilt,
        );

  factory SdkDatabaseRebuiltEvent.fromJson(Map<String, dynamic> json) {
    return SdkDatabaseRebuiltEvent(
      reason: _readString(json, 'reason'),
    );
  }
}

/// Local ordinary-history invalidation notification.
class SdkHistoryInvalidatedEvent extends SdkRecoveryEvent {
  final int peerType;
  final int peerId;
  final int minId;
  final int maxId;

  const SdkHistoryInvalidatedEvent({
    required this.peerType,
    required this.peerId,
    required this.minId,
    required this.maxId,
    required super.reason,
  }) : super(
          kind: SdkUpdateEvent.kindHistoryInvalidated,
        );

  factory SdkHistoryInvalidatedEvent.fromJson(Map<String, dynamic> json) {
    return SdkHistoryInvalidatedEvent(
      peerType: _readInt(json, 'peer_type'),
      peerId: _readInt(json, 'peer_id'),
      minId: _readInt(json, 'min_id'),
      maxId: _readInt(json, 'max_id'),
      reason: _readString(json, 'reason'),
    );
  }
}

/// E2EE QTS session gap notification.
class SdkEncryptedSessionGapEvent extends SdkRecoveryEvent {
  final int chatId;
  final int fromQts;
  final int toQts;

  const SdkEncryptedSessionGapEvent({
    required this.chatId,
    required this.fromQts,
    required this.toQts,
    required super.reason,
  }) : super(
          kind: SdkUpdateEvent.kindEncryptedSessionGap,
        );

  factory SdkEncryptedSessionGapEvent.fromJson(Map<String, dynamic> json) {
    return SdkEncryptedSessionGapEvent(
      chatId: _readInt(json, 'chat_id'),
      fromQts: _readInt(json, 'from_qts'),
      toQts: _readInt(json, 'to_qts'),
      reason: _readString(json, 'reason'),
    );
  }
}

/// Callback for native SDK update events.
typedef SdkUpdateListener = void Function(SdkUpdateEvent event);

int _readInt(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is num) {
    return value.toInt();
  }
  return 0;
}

int? _readOptionalInt(Map<String, dynamic> json, String key) {
  final value = json[key];
  if (value is num) {
    return value.toInt();
  }
  return null;
}

bool _readBool(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is bool ? value : false;
}

String _readString(Map<String, dynamic> json, String key) {
  final value = json[key];
  return value is String ? value : '';
}
