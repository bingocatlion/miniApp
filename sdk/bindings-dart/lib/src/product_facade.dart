/// Product-level SDK facade and capability metadata.
library mp_sdk.product_facade;

import 'dart:typed_data';

import 'auth.dart' as auth_lib;
import 'file.dart' as file_lib;
import 'messaging.dart' as messaging_lib;
import 'sdk_client.dart';

/// Product capability availability for the current Dart native binding.
enum ProductCapabilityStatus {
  available,
  limited,
  unsupported,
}

/// One product capability exposed by the SDK.
class ProductCapability {
  final String domain;
  final ProductCapabilityStatus status;
  final List<String> entrypoints;
  final String? reason;
  final String? nextAction;
  final String? category;
  final String? priority;
  final String? verification;

  const ProductCapability({
    required this.domain,
    required this.status,
    this.entrypoints = const [],
    this.reason,
    this.nextAction,
    this.category,
    this.priority,
    this.verification,
  });

  bool get isAvailable => status == ProductCapabilityStatus.available;

  bool get isLimited => status == ProductCapabilityStatus.limited;

  bool get isUsable => isAvailable || isLimited;

  Map<String, Object?> toJson() => {
        'domain': domain,
        'status': status.name,
        'entrypoints': entrypoints,
        if (reason != null) 'reason': reason,
        if (nextAction != null) 'next_action': nextAction,
        if (category != null) 'category': category,
        if (priority != null) 'priority': priority,
        if (verification != null) 'verification': verification,
      };
}

/// One actionable product capability gap for SDK integration planning.
class ProductCapabilityGap {
  final String domain;
  final ProductCapabilityStatus status;
  final List<String> entrypoints;
  final String reason;
  final String nextAction;
  final String category;
  final String priority;
  final String verification;

  const ProductCapabilityGap({
    required this.domain,
    required this.status,
    required this.entrypoints,
    required this.reason,
    required this.nextAction,
    required this.category,
    required this.priority,
    required this.verification,
  });

  Map<String, Object?> toJson() => {
        'domain': domain,
        'status': status.name,
        'entrypoints': entrypoints,
        'reason': reason,
        'next_action': nextAction,
        'category': category,
        'priority': priority,
        'verification': verification,
      };
}

/// Machine-readable summary of product facade availability.
class ProductCapabilitySummary {
  final int available;
  final int limited;
  final int unsupported;

  const ProductCapabilitySummary({
    required this.available,
    required this.limited,
    required this.unsupported,
  });

  int get total => available + limited + unsupported;

  bool get hasBlockingGaps => limited > 0 || unsupported > 0;

  Map<String, Object?> toJson() => {
        'available': available,
        'limited': limited,
        'unsupported': unsupported,
        'total': total,
        'has_blocking_gaps': hasBlockingGaps,
      };
}

/// Capability matrix for product-level App integration.
class ProductFacadeCapabilities {
  final List<ProductCapability> capabilities;

  const ProductFacadeCapabilities(this.capabilities);

  factory ProductFacadeCapabilities.nativeDart() {
    const nativeGapReason =
        'Native Dart C ABI does not expose this product facade yet. '
        'Use WASM bindings where available or wait for native facade symbols.';
    const nativeGapNextAction =
        'Add native Dart C ABI symbols, Dart wrappers, and backend E2E before '
        'advertising this product domain as usable.';
    const peerHistoryOnlyReason =
        'Native Dart C ABI exposes peer history through MessagingClient, '
        'but dedicated create/update/governance symbols are not available yet.';
    const peerHistoryOnlyNextAction =
        'Add native Dart C ABI symbols and Dart wrappers for create/update, '
        'membership, governance, discovery, and backend E2E before marking '
        'this product domain fully available.';
    const peerHistoryOnlyVerification =
        'Run Dart wrapper tests plus Backend E2E for create/update, '
        'membership, governance, discovery, and message history.';
    const nativeGapVerification =
        'Run Dart wrapper tests and Backend E2E for the product domain before '
        'marking it usable.';
    const feedMediaOnlyReason =
        'Native Dart C ABI exposes channel feed media publishing, but Feed '
        'review, comments, interactions, and reference management are not '
        'available in the Dart product facade yet.';
    const feedMediaOnlyNextAction =
        'Add Feed review, comments, interactions, references, Dart wrappers, '
        'and Backend E2E before marking this product domain fully available.';
    const feedMediaOnlyVerification =
        'Run Dart wrapper tests plus Backend E2E for channel feed media '
        'publishing, review, comments, interactions, and references.';
    return const ProductFacadeCapabilities([
      ProductCapability(
        domain: 'auth',
        status: ProductCapabilityStatus.available,
        entrypoints: ['AuthManager'],
      ),
      ProductCapability(
        domain: 'files',
        status: ProductCapabilityStatus.available,
        entrypoints: ['FileClient', 'FileManager'],
      ),
      ProductCapability(
        domain: 'messaging',
        status: ProductCapabilityStatus.available,
        entrypoints: [
          'MessagingClient.sendMessage',
          'MessagingClient.getMessageHistory',
          'MessagingClient.getUserMessageHistory',
          'MessagingClient.getMessageHistoryWithCursor',
        ],
      ),
      ProductCapability(
        domain: 'updates',
        status: ProductCapabilityStatus.available,
        entrypoints: [
          'SdkClient.updatesStream',
          'SdkUpdateEvent.decodeRecoveryEvent',
          'SdkClient.pendingRequestCount',
          'SdkClient.retryAllFailedRequests',
        ],
      ),
      ProductCapability(
        domain: 'app_kv',
        status: ProductCapabilityStatus.available,
        entrypoints: [
          'SdkClient.kvSet',
          'SdkClient.kvGet',
          'SdkClient.kvDelete'
        ],
      ),
      ProductCapability(
        domain: 'e2ee',
        status: ProductCapabilityStatus.available,
        entrypoints: [
          'SdkClient.e2eeRuntimeCapabilities',
          'SdkClient.e2eeInitPrivateRuntime',
          'SdkClient.e2eeEncryptPrivateWithAutoSession',
          'SdkClient.e2eeDecryptPrivate',
        ],
      ),
      ProductCapability(
        domain: 'groups',
        status: ProductCapabilityStatus.limited,
        entrypoints: ['ProductSdkFacade.groupMessages.getHistory'],
        reason: peerHistoryOnlyReason,
        nextAction: peerHistoryOnlyNextAction,
        category: 'product_facade_gap',
        priority: 'P1',
        verification: peerHistoryOnlyVerification,
      ),
      ProductCapability(
        domain: 'channels',
        status: ProductCapabilityStatus.limited,
        entrypoints: ['ProductSdkFacade.channelMessages.getHistory'],
        reason: peerHistoryOnlyReason,
        nextAction: peerHistoryOnlyNextAction,
        category: 'product_facade_gap',
        priority: 'P1',
        verification: peerHistoryOnlyVerification,
      ),
      ProductCapability(
        domain: 'feed',
        status: ProductCapabilityStatus.limited,
        entrypoints: ['ProductSdkFacade.feedMedia.sendToChannel'],
        reason: feedMediaOnlyReason,
        nextAction: feedMediaOnlyNextAction,
        category: 'product_facade_gap',
        priority: 'P1',
        verification: feedMediaOnlyVerification,
      ),
      ProductCapability(
        domain: 'matchmaking',
        status: ProductCapabilityStatus.unsupported,
        reason: nativeGapReason,
        nextAction: nativeGapNextAction,
        category: 'native_binding_gap',
        priority: 'P1',
        verification: nativeGapVerification,
      ),
      ProductCapability(
        domain: 'contacts',
        status: ProductCapabilityStatus.unsupported,
        reason: nativeGapReason,
        nextAction: nativeGapNextAction,
        category: 'native_binding_gap',
        priority: 'P1',
        verification: nativeGapVerification,
      ),
    ]);
  }

  ProductCapability? find(String domain) {
    final normalized = domain.trim().toLowerCase();
    for (final capability in capabilities) {
      if (capability.domain == normalized) {
        return capability;
      }
    }
    return null;
  }

  bool isAvailable(String domain) => find(domain)?.isAvailable ?? false;

  bool isUsable(String domain) => find(domain)?.isUsable ?? false;

  /// Require a domain to expose at least one usable production entrypoint.
  ///
  /// `limited` domains pass this check because they expose a documented
  /// sub-capability, but callers must inspect `status` before assuming full
  /// product coverage.
  ProductCapability requireUsable(String domain) {
    final capability = find(domain);
    if (capability == null) {
      throw UnsupportedError('Unknown SDK product capability: $domain');
    }
    if (!capability.isUsable) {
      throw UnsupportedError(
        'SDK product capability ${capability.domain} is not usable: '
        '${capability.reason ?? 'unsupported'}',
      );
    }
    return capability;
  }

  /// Require a domain to be fully available, rejecting `limited` capabilities.
  ProductCapability requireAvailable(String domain) {
    final capability = find(domain);
    if (capability == null) {
      throw UnsupportedError('Unknown SDK product capability: $domain');
    }
    if (!capability.isAvailable) {
      throw UnsupportedError(
        'SDK product capability ${capability.domain} is not fully available: '
        '${capability.reason ?? 'unsupported'}',
      );
    }
    return capability;
  }

  List<String> get availableDomains => capabilities
      .where((capability) => capability.isAvailable)
      .map((capability) => capability.domain)
      .toList(growable: false);

  List<String> get unsupportedDomains => capabilities
      .where((capability) =>
          capability.status == ProductCapabilityStatus.unsupported)
      .map((capability) => capability.domain)
      .toList(growable: false);

  List<String> get limitedDomains => capabilities
      .where((capability) => capability.isLimited)
      .map((capability) => capability.domain)
      .toList(growable: false);

  List<ProductCapabilityGap> get gaps => capabilities
      .where((capability) => !capability.isAvailable)
      .map(
        (capability) => ProductCapabilityGap(
          domain: capability.domain,
          status: capability.status,
          entrypoints: capability.entrypoints,
          reason: capability.reason ?? 'Capability is not fully available.',
          nextAction: capability.nextAction ??
              'Complete native bindings, Dart wrapper, and E2E validation.',
          category: capability.category ?? 'capability_gap',
          priority: capability.priority ?? 'P1',
          verification: capability.verification ??
              'Add tests and E2E evidence before marking fully available.',
        ),
      )
      .toList(growable: false);

  List<Map<String, Object?>> gapsToJson() =>
      gaps.map((gap) => gap.toJson()).toList(growable: false);

  ProductCapabilitySummary get summary => ProductCapabilitySummary(
        available: availableDomains.length,
        limited: limitedDomains.length,
        unsupported: unsupportedDomains.length,
      );

  List<Map<String, Object?>> toJson() =>
      capabilities.map((capability) => capability.toJson()).toList();
}

/// Product facade for channel-oriented Feed media publishing.
class ProductFeedMediaFacade {
  final messaging_lib.MessagingClient _messages;

  const ProductFeedMediaFacade._(this._messages);

  /// Normalize a Feed ID before passing it to native code.
  static String normalizeFeedId(String feedId) {
    final normalized = feedId.trim();
    if (normalized.isEmpty) {
      throw ArgumentError.value(feedId, 'feedId', 'must not be empty');
    }
    return normalized;
  }

  /// Validate channel target fields used by Feed media publishing.
  static void validateChannelTarget({
    required int channelId,
    required int channelAccessHash,
  }) {
    if (channelId <= 0) {
      throw ArgumentError.value(channelId, 'channelId', 'must be positive');
    }
    if (channelAccessHash == 0) {
      throw ArgumentError.value(
        channelAccessHash,
        'channelAccessHash',
        'must be non-zero',
      );
    }
  }

  /// Validate optional Feed source reference fields.
  static void validateSourceRef({
    int? sourceChannelId,
    int? sourceMessageId,
  }) {
    if ((sourceChannelId == null) != (sourceMessageId == null)) {
      throw ArgumentError(
        'sourceChannelId and sourceMessageId must be provided together',
      );
    }
    if (sourceChannelId != null && sourceChannelId <= 0) {
      throw ArgumentError.value(
        sourceChannelId,
        'sourceChannelId',
        'must be positive',
      );
    }
    if (sourceMessageId != null && sourceMessageId <= 0) {
      throw ArgumentError.value(
        sourceMessageId,
        'sourceMessageId',
        'must be positive',
      );
    }
  }

  Future<String> sendToChannel({
    required int channelId,
    required int channelAccessHash,
    required String feedId,
    required int contentKind,
    String? title,
    String? summary,
    String? caption,
    Uint8List? payload,
    int? sourceChannelId,
    int? sourceMessageId,
  }) {
    validateChannelTarget(
      channelId: channelId,
      channelAccessHash: channelAccessHash,
    );
    validateSourceRef(
      sourceChannelId: sourceChannelId,
      sourceMessageId: sourceMessageId,
    );
    return _messages.sendFeedMediaToChannel(
      channelId: channelId,
      channelAccessHash: channelAccessHash,
      feedId: normalizeFeedId(feedId),
      contentKind: contentKind,
      title: title,
      summary: summary,
      caption: caption,
      payload: payload,
      sourceChannelId: sourceChannelId,
      sourceMessageId: sourceMessageId,
    );
  }
}

/// Product facade for private user message history.
class ProductPrivateMessagesFacade {
  final messaging_lib.MessagingClient _messages;

  const ProductPrivateMessagesFacade._(this._messages);

  /// Build the canonical conversation ID used for native private history.
  static String conversationId(String userId) {
    final normalized = userId.trim();
    if (normalized.isEmpty) {
      throw ArgumentError.value(userId, 'userId', 'must not be empty');
    }
    return normalized;
  }

  Future<List<messaging_lib.Message>> getHistory({
    required String userId,
    int limit = 50,
    String? cursor,
  }) {
    return _messages.getUserMessageHistory(
      userId: conversationId(userId),
      limit: limit,
      cursor: cursor,
    );
  }
}

/// Product facade for group message history currently exposed by Dart native.
class ProductGroupMessagesFacade {
  final messaging_lib.MessagingClient _messages;

  const ProductGroupMessagesFacade._(this._messages);

  /// Build the canonical conversation ID used for native group history.
  static String conversationId(String groupId) {
    final normalized = groupId.trim();
    if (normalized.isEmpty) {
      throw ArgumentError.value(groupId, 'groupId', 'must not be empty');
    }
    return 'group:$normalized';
  }

  Future<List<messaging_lib.Message>> getHistory({
    required String groupId,
    int limit = 50,
    String? cursor,
  }) {
    return _messages.getMessageHistoryWithCursor(
      limit: limit,
      cursor: cursor,
      conversationId: conversationId(groupId),
    );
  }
}

/// Product facade for channel message history currently exposed by Dart native.
class ProductChannelMessagesFacade {
  final messaging_lib.MessagingClient _messages;

  const ProductChannelMessagesFacade._(this._messages);

  /// Build the canonical conversation ID used for native channel history.
  static String conversationId(String channelId) {
    final normalized = channelId.trim();
    if (normalized.isEmpty) {
      throw ArgumentError.value(channelId, 'channelId', 'must not be empty');
    }
    return 'channel:$normalized';
  }

  Future<List<messaging_lib.Message>> getHistory({
    required String channelId,
    int limit = 50,
    String? cursor,
  }) {
    return _messages.getMessageHistoryWithCursor(
      limit: limit,
      cursor: cursor,
      conversationId: conversationId(channelId),
    );
  }
}

/// Product-level facade that groups App-facing SDK entrypoints.
class ProductSdkFacade {
  final SdkClient _client;

  const ProductSdkFacade._(this._client);

  static ProductSdkFacade attach(SdkClient client) =>
      ProductSdkFacade._(client);

  ProductFacadeCapabilities get capabilities =>
      ProductFacadeCapabilities.nativeDart();

  auth_lib.AuthManager get auth => _client.authManager;

  file_lib.FileManager get files => _client.fileManager;

  messaging_lib.MessagingClient get messages => _client.messagingClient;

  ProductPrivateMessagesFacade get privateMessages =>
      ProductPrivateMessagesFacade._(_client.messagingClient);

  ProductGroupMessagesFacade get groupMessages =>
      ProductGroupMessagesFacade._(_client.messagingClient);

  ProductChannelMessagesFacade get channelMessages =>
      ProductChannelMessagesFacade._(_client.messagingClient);

  ProductFeedMediaFacade get feedMedia =>
      ProductFeedMediaFacade._(_client.messagingClient);

  Stream<SdkUpdateEvent> get updates => _client.updatesStream;

  Future<int> pendingUpdateRequestCount() => _client.pendingRequestCount();

  Future<List<dynamic>> pendingUpdateRequests() => _client.getPendingRequests();

  Future<int> retryFailedUpdateRequests() => _client.retryAllFailedRequests();

  Future<void> kvSet(String key, Uint8List value) => _client.kvSet(key, value);

  Future<Uint8List?> kvGet(String key) => _client.kvGet(key);

  Future<void> kvDelete(String key) => _client.kvDelete(key);

  Map<String, String> e2eeRuntimeCapabilities() =>
      _client.e2eeRuntimeCapabilities();

  /// Require a domain to expose at least one usable production entrypoint.
  void requireCapability(String domain) => capabilities.requireUsable(domain);

  /// Require a domain to be fully available, rejecting `limited` capabilities.
  void requireAvailableCapability(String domain) =>
      capabilities.requireAvailable(domain);
}
