import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';

import 'native_account_wire2_smoke.dart' show check, expectCode, openssl;

class _HostCache implements PlatformHostUserTokenProvider {
  String? token;
  int reads = 0;
  int refreshes = 0;
  final notified = Completer<HostTokenRefreshReason>();

  @override
  String? currentToken() {
    reads++;
    return token;
  }

  @override
  Future<void> requestRefresh(HostTokenRefreshReason reason) async {
    refreshes++;
    notified.complete(reason);
    throw StateError(
        'the host can reject its callback without breaking SDK renewal');
  }
}

class _CredentialPort implements PlatformSecureCredentialStore {
  String? namespace;
  int reads = 0;
  int deletes = 0;

  /// Verifies the SDK scopes all port calls to the exact same private profile.
  void _checkSlot(String ns, String key) {
    check(RegExp(r'^app-refresh-v1-[a-f0-9]{64}$').hasMatch(ns),
        'Expected a device-scoped credential namespace');
    check(key == 'grants' && (namespace ??= ns) == ns,
        'Secure IO must address the same grants slot');
  }

  @override
  Future<Uint8List?> get(String ns, String key) async {
    _checkSlot(ns, key);
    reads++;
    return null;
  }

  @override
  Future<void> put(String ns, String key, Uint8List value) async {
    throw StateError('this fixture never issues a refresh grant');
  }

  @override
  Future<void> delete(String ns, String key) async {
    _checkSlot(ns, key);
    deletes++;
  }
}

/// Uses the real Dart isolate with the same signed, loopback Auth contract as Harmony.
Future<void> main() async {
  final env = Platform.environment;
  final config =
      jsonDecode(env['MP_TEST_MAPPED_CONFIG']!) as Map<String, dynamic>;
  final wire = config['im'] as Map<String, dynamic>;
  final appId = wire['app_ref'] as String;
  final storage = config['storage_root'] as String;
  final cache = _HostCache();
  final credentials = _CredentialPort();
  var proofs = 0;
  final sdk = await MpSdk.create(
    hostKey: config['host_key'] as String,
    hostSecret: config['host_secret'] as String,
    baseUrl: Uri.parse(config['base_url'] as String),
    storageRoot: storage,
    deviceId: 'dart-mapped-account-fixture',
    platform: 'android',
    devicePublicKey: _decode(config['device_public_key_b64'] as String),
    signDevice: (challenge) async {
      final payload = File('$storage/dart-mapped-proof-${++proofs}');
      await payload.writeAsBytes(challenge);
      try {
        return await openssl([
          'pkeyutl',
          '-sign',
          '-rawin',
          '-inkey',
          env['MP_TEST_MAPPED_KEY']!,
          '-in',
          payload.path,
        ]);
      } finally {
        await payload.delete();
      }
    },
    hostUserTokenProvider: cache,
    secureCredentialStore: credentials,
    im: PlatformWire2Config(
      appRef: appId,
      noisePrivateKey: _decode(wire['noise_private_key_b64'] as String),
    ),
  );
  var step = 'initial binding';
  try {
    final launch = await sdk.prepareLaunch('demo_harmony');
    final ticket = launch['ticket'] as String;
    check(
        credentials.reads == 0, 'Launch preparation must not read credentials');
    await expectCode(sdk.bindApp(appId, launchTicket: 'invalid'), 1302);
    check(cache.reads == 0, 'Invalid tickets did not use the host cache');
    await expectCode(sdk.bindApp(appId, launchTicket: ticket), 9011);
    check(
        cache.reads == 1, 'An admitted launch requested the cached token once');
    cache.token = env['MP_TEST_MAPPED_TOKEN'];
    final app = await sdk.bindApp(appId, launchTicket: ticket);
    check(cache.reads == 2, 'The successful bind used the cache');
    check(credentials.reads == 1, 'The bound account read its grant vault');
    step = 'renew and switch accounts';
    await expectCode(app.im(), 3414);
    check(await cache.notified.future == HostTokenRefreshReason.rejected,
        'Expected the rejection reason');
    cache.token = env['MP_TEST_MAPPED_ROTATED_TOKEN'];
    await sdk.updateHostUserToken(cache.token!);
    check(await app.userRef() == env['MP_TEST_MAPPED_USER'],
        'Same account keeps its application handle');
    await expectCode(app.im(), 3413);
    await expectCode(
        sdk.updateHostUserToken(env['MP_TEST_MAPPED_FOREIGN_TOKEN']!), 3414);
    await expectCode(app.userRef(), 9010);
    await expectCode(sdk.bindApp(appId, launchTicket: ticket), 1302);
    check(cache.refreshes == 1 && cache.reads == 2,
        'Rejection and cache access counts');
    check(credentials.deletes == 1,
        'Switching principals must clear stored grants');
    step = 'reauthorize after a switch';
    final relaunched = await sdk.prepareLaunch('demo_harmony');
    final rebound = await sdk.bindApp(
      appId,
      launchTicket: relaunched['ticket'] as String,
    );
    step = 'unbind the application';
    await sdk.unbindApp(appId, keepData: true);
    await expectCode(rebound.userRef(), 9010);
    check(credentials.reads == 3 && credentials.deletes == 1,
        'Unbind checks the selected app grants without deleting an empty vault');
    step = 'log out';
    await expectCode(sdk.onHostLogout(), 1003);
    check(credentials.deletes == 2,
        'Logout must clear stored grants even when IM cleanup cannot reach the gateway');
  } on PlatformSdkError catch (error) {
    stderr.writeln(
        'Dart mapped host step "$step" failed with code ${error.code}');
    rethrow;
  } finally {
    await sdk.shutdown();
  }
  check(
      credentials.deletes == 2, 'Normal shutdown must preserve stored grants');
  stdout.writeln('DART_MAPPED_HOST_PASS');
}

/// Decodes the base64url key bytes used by the shared fixture.
Uint8List _decode(String value) => base64Url.decode(base64Url.normalize(value));
