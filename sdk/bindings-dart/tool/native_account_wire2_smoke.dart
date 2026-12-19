import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:mp_sdk/mp_sdk.dart';

final env = Platform.environment;
final random = Random.secure();

/// Checks test expectations in both JIT and ahead-of-time runtimes.
void check(bool condition, String message) {
  if (!condition) throw StateError(message);
}

/// Verifies the precise platform code without printing any credential values.
Future<void> expectCode(Future<Object?> work, int expected) async {
  try {
    await work;
  } on PlatformSdkError catch (error) {
    check(error.code == expected, 'Expected $expected, received ${error.code}');
    return;
  }
  throw StateError('Expected platform error $expected');
}

/// Uses an ephemeral Ed25519 key held by the local test keystore.
Future<Uint8List> openssl(List<String> arguments) async {
  final result = await Process.run(
    env['MP_TEST_DART_OPENSSL'] ?? 'openssl',
    arguments,
    stdoutEncoding: null,
  );
  check(result.exitCode == 0, 'OpenSSL test key operation failed');
  return Uint8List.fromList(result.stdout as List<int>);
}

/// Waits for a committed outbox receipt or for the peer history to catch up.
Future<T> committed<T>(Future<T?> Function() read) async {
  final remaining = Stopwatch()..start();
  do {
    final item = await read();
    if (item != null) return item;
    await Future<void>.delayed(const Duration(milliseconds: 25));
  } while (remaining.elapsed < const Duration(seconds: 10));
  throw StateError('Timed out waiting for the committed Wire2 message');
}

/// Generates a UUIDv7; the caller keeps it through retries.
String messageId() {
  final millis =
      DateTime.now().millisecondsSinceEpoch.toRadixString(16).padLeft(12, '0');
  final tail =
      List.generate(18, (_) => random.nextInt(16).toRadixString(16)).join();
  return '${millis.substring(0, 8)}-${millis.substring(8)}-7${tail.substring(0, 3)}'
      '-8${tail.substring(3, 6)}-${tail.substring(6)}';
}

/// Exercises actual Auth, distribution, queued IM sends and bidirectional history.
Future<void> main() async {
  final appId = env['MP_TEST_NATIVE_APP']!;
  final contact = env['MP_TEST_NATIVE_CONTACT']!;
  final password = env['MP_TEST_NATIVE_PASSWORD']!;
  final peer = env['MP_TEST_NATIVE_MOBILE_PEER']!;
  final state = await Directory.systemTemp.createTemp('mp-dart-account-');
  final key = '${state.path}/device.pem';
  final input = StreamIterator(
    stdin.transform(utf8.decoder).transform(const LineSplitter()),
  );
  MpSdk? sdk;
  var prompts = 0;
  var proofs = 0;
  var step = 'create';
  String? verifiedUser;
  try {
    await openssl(['genpkey', '-algorithm', 'ED25519', '-out', key]);
    final der =
        await openssl(['pkey', '-in', key, '-pubout', '-outform', 'DER']);
    final publicKey = der.sublist(der.length - 32);
    final host = sdk = await MpSdk.create(
      hostKey: env['MP_TEST_NATIVE_HOST_KEY']!,
      hostSecret: env['MP_TEST_NATIVE_HOST_SECRET']!,
      baseUrl: Uri.parse(env['MP_TEST_NATIVE_DIST_ORIGIN']!),
      authIssuer: Uri.parse(env['MP_TEST_NATIVE_AUTH_ORIGIN']!),
      storageRoot: env['MP_TEST_NATIVE_STORAGE']!,
      deviceId: 'dart-native-account-fixture',
      platform: 'android',
      devicePublicKey: publicKey,
      signDevice: (challenge) async {
        final payload = File('${state.path}/proof-${++proofs}');
        await payload.writeAsBytes(challenge);
        try {
          return await openssl([
            'pkeyutl',
            '-sign',
            '-rawin',
            '-inkey',
            key,
            '-in',
            payload.path,
          ]);
        } finally {
          await payload.delete();
        }
      },
      nativeAccount: true,
      consentUi: (prompt) async {
        check(
            prompt.appName.isNotEmpty &&
                prompt.scopes.single.name == 'im.session',
            'Unexpected issuer prompt');
        return ++prompts > 1;
      },
      im: PlatformWire2Config(
        appRef: appId,
        expectedGateway: Uri.parse(env['MP_TEST_NATIVE_MOBILE_WIRE']!),
        noisePrivateKey:
            Uint8List.fromList(List.generate(32, (_) => random.nextInt(256))),
      ),
    );
    step = 'prepare launch and require login';
    final first = await host.prepareLaunch(appId);
    final ticket = first['ticket'] as String;
    check(first['allowed'] == true, 'Distribution must allow the app');
    await expectCode(host.bindApp(appId, launchTicket: ticket), 9011);
    step = 'request registration code';
    final ttl =
        await host.requestNativeAccountCode(contact, NativeOtpPurpose.register);
    check(ttl == 600, 'Unexpected OTP expiry');
    stdout.writeln('native-account-control:code');
    check(await input.moveNext(), 'No OTP delivered by the local worker');
    step = 'register and bind';
    final user = await host.registerNativeAccount(
      contact,
      NativeLoginIdKind.email,
      password: password,
      otp: input.current,
    );
    check(RegExp(r'^mp_usr_[A-Z0-9]{26}$').hasMatch(user),
        'Wrong user reference');
    final registered = await host.bindApp(appId, launchTicket: ticket);
    check(await registered.userRef() == user,
        'The original launch must bind after registration');
    await host.onHostLogout();
    await expectCode(registered.userRef(), 9010);

    step = 'sign in with password';
    final launch = await host.prepareLaunch(appId);
    final signedIn = await host.loginNativeAccount(
        contact, NativeLoginProof.password(password));
    check(signedIn == user,
        'Password sign-in must resolve the registered account');
    step = 'bind and authorize IM';
    final app =
        await host.bindApp(appId, launchTicket: launch['ticket'] as String);
    await expectCode(app.im(), 3413);
    await expectCode(app.imWithConsent(), 9003);
    final im = await app.imWithConsent();
    check(prompts == 2 && proofs > 1,
        'Expected distinct device signing and authorization');
    final local = im.userId;
    check(local != peer && BigInt.parse(local) > BigInt.zero,
        'Invalid authenticated peer ID');
    final conversation = BigInt.parse(local) < BigInt.parse(peer)
        ? 'dm:$local:$peer'
        : 'dm:$peer:$local';
    final id = messageId();
    step = 'send and confirm outbox receipt';
    await im.send(conversation, id, 'dart to peer');
    final receipt = await committed(() async {
      final status = await im.sendStatus(id);
      check(status?['state'] != 'rejected', 'Wire2 rejected the message');
      return status?['state'] == 'sent' ? status : null;
    });
    check(receipt['conv_seq'] == '1', 'Unexpected send receipt sequence');
    step = 'wait for first Wire2 catch-up';
    await committed(() async {
      final readiness = await app.readiness();
      return readiness['im'] == 'caught_up' ? readiness : null;
    });
    step = 'read committed reply';
    final incoming = await committed(() async {
      final page = await im.history(conversation);
      final messages = (page['messages'] as List).cast<Map<String, dynamic>>();
      return messages
          .where((message) => message['conv_seq'] == '2')
          .firstOrNull;
    });
    check(
        incoming['author_user_id'] == peer &&
            incoming['text'] == 'peer to dart',
        'The committed reply must carry the original peer and text');
    await host.onHostLogout();
    step = 'revoke the original IM session';
    await expectCode(im.history(conversation), 9010);

    step = 'sign in with a delivered code';
    await expectCode(
        host.requestNativeAccountCode(contact, NativeOtpPurpose.login), 1005);
    final encodedKey =
        publicKey.map((byte) => byte.toRadixString(16).padLeft(2, '0')).join();
    stdout.writeln('native-account-control:age-registration:$encodedKey');
    check(await input.moveNext() && input.current == 'ready',
        'No local clock adjustment');
    final codeTtl =
        await host.requestNativeAccountCode(contact, NativeOtpPurpose.login);
    check(codeTtl == 600, 'Unexpected login-code expiry');
    stdout.writeln('native-account-control:code');
    check(
        await input.moveNext(), 'No login code delivered by the local worker');
    final otpUser = await host.loginNativeAccount(
        contact, NativeLoginProof.otp(input.current));
    check(otpUser == user, 'OTP sign-in must resolve the original account');
    await host.onHostLogout();

    step = 'shut down';
    await Future.wait([host.shutdown(), host.shutdown()]);
    await expectCode(host.prepareLaunch(appId), 9010);
    verifiedUser = user;
  } on PlatformSdkError catch (error) {
    stderr.writeln('Dart platform step "$step" failed with code ${error.code}');
    rethrow;
  } finally {
    await sdk?.shutdown();
    await state.delete(recursive: true);
  }
  stdout.writeln('native-account-control:user:$verifiedUser');
  await input.cancel();
}
