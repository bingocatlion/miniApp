import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';

import 'error.dart';
import 'native_async.dart' show freeNativeSecret;
import 'platform_host_bindings.dart';

/// Signs the SDK challenge with the host's enrolled Ed25519 key.
typedef PlatformDeviceSigner = Future<Uint8List> Function(Uint8List challenge);

/// Displays the issuer's authorization prompt in the trusted host.
typedef PlatformConsentUi = Future<bool> Function(PlatformConsentPrompt prompt);

enum HostTokenRefreshReason { rejected }

/// Cache and renewal callbacks for a mapped account owned by the trusted host.
abstract interface class PlatformHostUserTokenProvider {
  /// Reads the in-memory token without disk or network access.
  String? currentToken();

  /// Schedules host-owned renewal. Submit the result with [MpSdk.updateHostUserToken].
  Future<void> requestRefresh(HostTokenRefreshReason reason);
}

/// An isolate-safe port backed by the host's protected credential storage.
abstract interface class PlatformSecureCredentialStore {
  /// Returns a copy of the record, or null when missing.
  Future<Uint8List?> get(String namespace, String key);

  /// Returns after the replacement is atomic and durable.
  Future<void> put(String namespace, String key, Uint8List value);

  /// Returns after the record is durably deleted. Missing records are accepted.
  Future<void> delete(String namespace, String key);
}

/// Issuer-supplied display fields. The SDK checks the scope before authorization.
class PlatformConsentPrompt {
  final String appName;
  final String? appIcon;
  final List<PlatformConsentScope> scopes;

  PlatformConsentPrompt._(Map<String, dynamic> json)
      : appName = (json['app'] as Map)['name'] as String,
        appIcon = (json['app'] as Map)['icon'] as String?,
        scopes = List.unmodifiable(
          (json['scopes'] as List).map(
              (scope) => PlatformConsentScope._(scope as Map<String, dynamic>)),
        );
}

/// Localized permission information for the trusted host's prompt.
class PlatformConsentScope {
  final String name;
  final String title;
  final String description;

  PlatformConsentScope._(Map<String, dynamic> json)
      : name = json['scope'] as String,
        title = json['title'] as String,
        description = json['description'] as String;
}

enum NativeOtpPurpose { register, login }

enum NativeLoginIdKind { email, phone }

/// Exactly one proof for a native-account login.
class NativeLoginProof {
  final String _field;
  final String _proof;

  const NativeLoginProof.password(this._proof) : _field = 'password';
  const NativeLoginProof.otp(this._proof) : _field = 'otp';
}

/// Numeric SDK or issuer error and its structured detail.
class PlatformSdkError extends ApiError {
  final String errorKey;
  final bool retryable;
  final Object? details;

  const PlatformSdkError(
    super.code,
    super.message, {
    this.errorKey = 'error.general',
    this.retryable = false,
    this.details,
  });

  factory PlatformSdkError._fromJson(int fallback, Object? payload) {
    if (payload is! Map<String, dynamic>) {
      return PlatformSdkError(fallback, 'Platform SDK call failed');
    }
    return PlatformSdkError(
      payload['code'] as int? ?? fallback,
      payload['message'] as String? ?? 'Platform SDK call failed',
      errorKey: payload['error_key'] as String? ?? 'error.general',
      retryable: payload['retryable'] as bool? ?? false,
      details: payload['details'],
    );
  }
}

/// Independent X25519 transport key and Wire2 routing for the bound application.
class PlatformWire2Config {
  final String appRef;
  final Uint8List noisePrivateKey;
  final Uri? expectedGateway;

  const PlatformWire2Config({
    required this.appRef,
    required this.noisePrivateKey,
    this.expectedGateway,
  });

  Map<String, Object?> _toJson() => {
        'app_ref': appRef,
        'noise_private_key_b64': _encodeKey(noisePrivateKey),
        'expected_gateway': expectedGateway?.toString(),
      };
}

/// One trusted SDK host. Await [shutdown] before disposing its Flutter isolate.
class MpSdk {
  final PlatformHostBindings _ffi;
  final PlatformDeviceSigner _signer;
  final PlatformConsentUi? _consent;
  final PlatformHostUserTokenProvider? _hostTokens;
  final PlatformSecureCredentialStore? _credentialStore;
  final _pending = <int, Completer<Object?>>{};
  late final ffi.NativeCallable<PlatformPortNotice> _ports;
  late final ffi.NativeCallable<PlatformResultNotice> _results;
  late final ffi.Pointer<ffi.Void> _handle;
  Future<void>? _closing;
  Future<void> _storageTail = Future.value();
  int _next = 0;

  MpSdk._(
    this._ffi,
    this._signer,
    this._consent,
    this._hostTokens,
    this._credentialStore,
  );

  /// Opens the foundation off the caller's isolate, retaining the host callbacks on it.
  static Future<MpSdk> create({
    required String hostKey,
    required String hostSecret,
    required Uri baseUrl,
    Uri? authIssuer,
    required String storageRoot,
    required String deviceId,
    required String platform,
    required Uint8List devicePublicKey,
    required PlatformDeviceSigner signDevice,
    bool nativeAccount = false,
    PlatformConsentUi? consentUi,
    PlatformHostUserTokenProvider? hostUserTokenProvider,
    PlatformSecureCredentialStore? secureCredentialStore,
    PlatformWire2Config? im,
  }) async {
    final sdk = MpSdk._(
      await PlatformHostBindings.load(),
      signDevice,
      consentUi,
      hostUserTokenProvider,
      secureCredentialStore,
    );
    await sdk._initialize({
      'host_key': hostKey,
      'host_secret': hostSecret,
      'base_url': baseUrl.toString(),
      'auth_issuer': authIssuer?.toString(),
      'storage_root': storageRoot,
      'device_id': deviceId,
      'platform': platform,
      'device_public_key_b64': _encodeKey(devicePublicKey),
      'native_account': nativeAccount,
      'mapped_host_token_port': hostUserTokenProvider != null,
      'secure_credential_store_port': secureCredentialStore != null,
      'im': im?._toJson(),
    });
    return sdk;
  }

  /// Owns both listeners on the calling isolate while the foundation opens off-isolate.
  Future<void> _initialize(Map<String, Object?> config) async {
    _ports = ffi.NativeCallable<PlatformPortNotice>.listener(
      (int id) => unawaited(_answerPort(id)),
    );
    _results = ffi.NativeCallable<PlatformResultNotice>.listener(_finish);
    try {
      _handle = ffi.Pointer<ffi.Void>.fromAddress(
        await _openFoundation(config, _ports.nativeFunction.address),
      );
    } catch (_) {
      _ports.close();
      _results.close();
      rethrow;
    }
  }

  /// Obtains a platform launch plan and its canonical app ticket.
  Future<Map<String, dynamic>> prepareLaunch(String appId) async =>
      await _call('prepare_launch', argument: appId) as Map<String, dynamic>;

  /// Binds the authorized app; reports 9011 if native sign-in is still required.
  Future<AppSession> bindApp(
    String appId, {
    required String launchTicket,
    String? hostUserToken,
  }) async {
    final bound = await _call('bind_app', argument: appId, body: {
      'launch_ticket': launchTicket,
      'host_user_token': hostUserToken,
    }) as Map<String, dynamic>;
    return AppSession._(this, bound['session_id'] as String);
  }

  /// Sends a registration or sign-in code and returns its TTL in seconds.
  Future<int> requestNativeAccountCode(
    String loginId,
    NativeOtpPurpose purpose,
  ) async {
    final issued = await _account({
      'method': 'request_code',
      'login_id': loginId,
      'purpose': purpose.name,
    });
    return issued['expires_in'] as int;
  }

  /// Registers the native user and binds the signed-in device.
  Future<String> registerNativeAccount(
    String loginId,
    NativeLoginIdKind kind, {
    required String password,
    required String otp,
  }) async {
    final user = await _account({
      'method': 'register',
      'login_id': loginId,
      'kind': kind.name,
      'password': password,
      'otp': otp,
    });
    return user['user_ref'] as String;
  }

  /// Authenticates and replaces the anonymous device session.
  Future<String> loginNativeAccount(
      String loginId, NativeLoginProof proof) async {
    final user = await _account({
      'method': 'login',
      'login_id': loginId,
      'proof': {proof._field: proof._proof},
    });
    return user['user_ref'] as String;
  }

  /// Submits a renewed credential for this mapped host's current account.
  Future<void> updateHostUserToken(String token) async {
    await _call('update_host_user_token', argument: token);
  }

  /// Clears the host identity and invalidates its existing app handles.
  Future<void> onHostLogout() async {
    await _call('logout');
  }

  /// Revokes this application's leases and credentials, keeping regular data on request.
  Future<void> unbindApp(String appId, {required bool keepData}) async {
    await _call('unbind_app', argument: appId, body: {'keep_data': keepData});
  }

  /// Stops native work and closes both isolate listeners. Concurrent calls share the result.
  Future<void> shutdown() => _closing ??= _shutdown();

  Future<Map<String, dynamic>> _account(Map<String, Object?> body) async =>
      await _call('native_account', body: body) as Map<String, dynamic>;

  Future<void> _shutdown() async {
    try {
      await _call('shutdown');
    } finally {
      await Future.wait(
        _pending.values.map(
          (pending) =>
              pending.future.then<void>((_) {}, onError: (Object _) {}),
        ),
      );
      await _storageTail;
      _ffi.free(_handle);
      _ports.close();
      _results.close();
    }
  }

  /// Copies borrowed input into the ABI and completes on the Dart isolate.
  Future<Object?> _call(
    String operation, {
    String? argument,
    Map<String, Object?>? body,
  }) async {
    if (_closing != null) {
      throw const PlatformSdkError(9010, 'The platform SDK is closed');
    }
    final nativeOperation = operation.toNativeUtf8();
    final nativeArgument = argument?.toNativeUtf8() ?? ffi.nullptr;
    final request =
        body == null ? ffi.nullptr : jsonEncode(body).toNativeUtf8();
    final id = ++_next;
    final completion = Completer<Object?>();
    _pending[id] = completion;
    try {
      _ffi.invoke(_handle, id, nativeOperation.cast(), nativeArgument.cast(),
          request.cast(), _results.nativeFunction);
    } catch (_) {
      _pending.remove(id);
      rethrow;
    } finally {
      malloc.free(nativeOperation);
      freeNativeSecret(nativeArgument);
      freeNativeSecret(request);
    }
    return completion.future;
  }

  /// Decodes a transferred reply and resolves the matching Dart request.
  void _finish(int id, int code, ffi.Pointer<ffi.Char> response) {
    final pending = _pending.remove(id);
    try {
      final payload = _takeJson(response);
      if (code != 0) throw PlatformSdkError._fromJson(code, payload);
      pending?.complete(payload);
    } catch (error, trace) {
      pending?.completeError(error, trace);
    }
  }

  /// Responds on the isolate. A port returning after shutdown never calls the freed SDK.
  Future<void> _answerPort(int id) async {
    if (_closing != null) return;
    var code = 0;
    Map<String, Object?>? answer;
    try {
      final request = _takeJson(_ffi.portRequest(_handle, id));
      if (request == null) return;
      final envelope = request as Map<String, dynamic>;
      final body = envelope['request'] as Map<String, dynamic>;
      final port = envelope['port'] as String;
      switch (port) {
        case 'device.sign':
          final challenge = base64Url.decode(
            base64Url.normalize(body['message_b64'] as String),
          );
          final signature = await _signer(challenge);
          if (signature.length != 64) {
            throw const PlatformSdkError(
                1001, 'Invalid Ed25519 signature length');
          }
          answer = {'signature_b64': _encodeKey(signature)};
        case 'auth.consent':
          final ui = _consent;
          if (ui == null) {
            code = 9012;
          } else {
            final prompt = PlatformConsentPrompt._(body);
            answer = await ui(prompt)
                ? {
                    'decision': 'approve',
                    'granted_scopes':
                        prompt.scopes.map((scope) => scope.name).toList(),
                  }
                : {'decision': 'deny'};
          }
        case 'auth.host_user_token.current':
          final token = _hostTokens?.currentToken();
          if (token != null) answer = {'token': token};
        case 'auth.host_user_token.refresh':
          final provider = _hostTokens;
          if (provider == null) {
            code = 9012;
          } else {
            final reason =
                HostTokenRefreshReason.values.byName(body['reason'] as String);
            await provider.requestRefresh(reason);
          }
        case 'secure_storage.get':
        case 'secure_storage.put':
        case 'secure_storage.delete':
          answer = await _storageRequest(port, body);
        default:
          code = 9012;
      }
    } on PlatformSdkError catch (error) {
      code = error.code;
    } catch (_) {
      code = 9003;
    }
    if (_closing != null) return;
    final json =
        answer == null ? ffi.nullptr : jsonEncode(answer).toNativeUtf8();
    try {
      _ffi.portComplete(_handle, id, code, json.cast());
    } finally {
      freeNativeSecret(json);
    }
  }

  /// Orders protected IO even after a native caller times out or begins shutting down.
  Future<Map<String, Object?>?> _storageRequest(
    String port,
    Map<String, dynamic> body,
  ) {
    final store = _credentialStore;
    if (store == null) {
      throw const PlatformSdkError(
          9012, 'Secure credential storage unavailable');
    }
    final ns = body['ns'] as String;
    final key = body['key'] as String;
    final operation = _storageTail.then<Map<String, Object?>?>((_) async {
      if (_closing != null) {
        throw const PlatformSdkError(9010, 'The platform SDK is closed');
      }
      if (port == 'secure_storage.get') {
        final value = await store.get(ns, key);
        if (value == null) return null;
        try {
          return {'value_b64': base64Encode(value)};
        } finally {
          value.fillRange(0, value.length, 0);
        }
      }
      if (port == 'secure_storage.put') {
        final value = base64Decode(body['value_b64'] as String);
        try {
          await store.put(ns, key, value);
        } finally {
          value.fillRange(0, value.length, 0);
        }
      } else {
        await store.delete(ns, key);
      }
      return null;
    });
    // The operation still reports the error to the outstanding SDK caller.
    _storageTail = operation.then<void>((_) {}, onError: (Object _) {});
    return operation;
  }

  /// Returns decoded native JSON and frees the transferred C allocation.
  Object? _takeJson(ffi.Pointer<ffi.Char> response) =>
      _readNativeJson(_ffi, response);
}

/// A lease bound to one app launch and its authenticated device.
class AppSession {
  final MpSdk _sdk;
  final String _id;

  AppSession._(this._sdk, this._id);

  /// Reads the current user reference. Revoked leases report 9010.
  Future<String> userRef() async => (await _snapshot())['user_ref'] as String;

  /// Reads readiness for this bound app. History requires IM state `caught_up`.
  Future<Map<String, dynamic>> readiness() async =>
      (await _snapshot())['readiness'] as Map<String, dynamic>;

  Future<Map<String, dynamic>> _snapshot() async =>
      await _sdk._call('app_session', argument: _id) as Map<String, dynamic>;

  /// Opens the bound Wire2 session using an existing authorization.
  Future<AppImSession> im() => _open('open');

  /// Opens Wire2, asking the trusted host for authorization when necessary.
  Future<AppImSession> imWithConsent() => _open('open_with_consent');

  Future<AppImSession> _open(String method) async {
    final opened = await _im({'method': method}) as Map<String, dynamic>;
    return AppImSession._(this, opened['user_id'] as String);
  }

  Future<Object?> _im(Map<String, Object?> body) =>
      _sdk._call('app_im', argument: _id, body: body);
}

/// An application-owned PLAIN IM session on the shared SDK runtime.
class AppImSession {
  final AppSession _app;

  /// Decimal authenticated Wire2 user ID.
  final String userId;

  AppImSession._(this._app, this.userId);

  /// Queues a text message. Reuse its UUID when retrying.
  Future<void> send(
      String conversation, String clientMessageId, String text) async {
    await _app._im({
      'method': 'send',
      'conversation': conversation,
      'client_message_id': clientMessageId,
      'text': text,
    });
  }

  /// Reads the queue state or committed receipt, if present.
  Future<Map<String, dynamic>?> sendStatus(String clientMessageId) async =>
      await _app._im({
        'method': 'send_status',
        'client_message_id': clientMessageId,
      }) as Map<String, dynamic>?;

  /// Reads the latest committed messages for a private conversation.
  Future<Map<String, dynamic>> history(String conversation,
          {int limit = 30}) async =>
      await _app._im({
        'method': 'history',
        'conversation': conversation,
        'limit': limit,
      }) as Map<String, dynamic>;

  /// Disconnects the low-level transport, retaining the bound app.
  Future<void> disconnect() async {
    await _app._im({'method': 'disconnect'});
  }
}

String _encodeKey(Uint8List bytes) =>
    base64UrlEncode(bytes).replaceAll('=', '');

/// Transfers just the options and listener address to the initialization isolate.
Future<int> _openFoundation(Map<String, Object?> config, int portAddress) =>
    Isolate.run(() async {
      final bindings = await PlatformHostBindings.load();
      final payload = jsonEncode(config).toNativeUtf8();
      final error = calloc<ffi.Pointer<ffi.Char>>();
      try {
        final listener =
            ffi.Pointer<ffi.NativeFunction<PlatformPortNotice>>.fromAddress(
                portAddress);
        final handle = bindings.create(payload.cast(), listener, error);
        if (handle == ffi.nullptr) {
          throw PlatformSdkError._fromJson(
              9010, _readNativeJson(bindings, error.value));
        }
        return handle.address;
      } finally {
        freeNativeSecret(payload);
        calloc.free(error);
      }
    });

/// Reads the owned JSON before releasing it with its originating allocator.
Object? _readNativeJson(
  PlatformHostBindings bindings,
  ffi.Pointer<ffi.Char> response,
) {
  if (response == ffi.nullptr) return null;
  try {
    return jsonDecode(response.cast<Utf8>().toDartString());
  } finally {
    bindings.freeString(response);
  }
}
