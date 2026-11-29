import 'dart:convert';
import 'dart:io';

import 'package:mp_sdk/src/auth.dart';
import 'package:mp_sdk/src/error.dart';
import 'package:test/test.dart';

void main() {
  test('native auth lets the Dart isolate serve HTTP and preserves call order',
      () async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final auth = AuthManager('http://127.0.0.1:${server.port}');
    addTearDown(auth.dispose);
    final requests = <String>[];
    final events = <bool>[];
    final subscription = auth.authStateStream.listen(events.add);
    addTearDown(subscription.cancel);
    server.listen((request) async {
      requests.add(request.uri.path);
      final response = request.response;
      response.headers.contentType = ContentType.json;
      final body = await utf8.decoder.bind(request).join();
      switch (request.uri.path) {
        case '/api/v1/auth/login':
          final login = jsonDecode(body) as Map<String, dynamic>;
          expect(login['username'], 'fixture-user');
          expect(login['password'], 'fixture-password');
          response.write(jsonEncode({
            'access_token': 'fixture-access',
            'refresh_token': 'fixture-refresh',
            'expires_in': 3600,
          }));
        case '/auth/refresh':
          final refresh = jsonDecode(body) as Map<String, dynamic>;
          expect(refresh['refresh_token'], 'fixture-refresh');
          response.write(jsonEncode({
            'access_token': 'fixture-rotated',
            'refresh_token': 'fixture-next-refresh',
            'expires_in': 3600,
          }));
        case '/api/v1/auth/logout':
          expect(request.headers.value(HttpHeaders.authorizationHeader),
              'Bearer fixture-rotated');
          if (requests.where((path) => path == request.uri.path).length == 1) {
            response.statusCode = HttpStatus.conflict;
            response.write('fixture-revoke-conflict');
          }
        default:
          fail('Unexpected HTTP path ${request.uri.path}');
      }
      await response.close();
    });

    final login = auth.login('fixture-user', 'fixture-password');
    final refresh = auth.refreshToken();
    final token = auth.getToken();
    await Future.wait([login, refresh]);
    expect(await token, 'fixture-rotated');
    expect(await auth.isAuthenticated(), isTrue);
    await expectLater(
      auth.logout(),
      throwsA(isA<ApiError>()
          .having((error) => error.code, 'status', HttpStatus.conflict)
          .having((error) => error.toString(), 'detail',
              contains('fixture-revoke-conflict'))),
    );
    expect(await auth.getToken(), 'fixture-rotated');
    await auth.logout();
    expect(await auth.getToken(), isNull);
    expect(await auth.isAuthenticated(), isFalse);
    expect(requests, [
      '/api/v1/auth/login',
      '/auth/refresh',
      '/api/v1/auth/logout',
      '/api/v1/auth/logout',
    ]);
    expect(events, [false]);
  },
      skip: !Platform.environment.containsKey('MP_SDK_FFI_LIB_PATH'),
      timeout: const Timeout(Duration(seconds: 45)));

  test('accepted native auth calls finish after disposal', () async {
    final auth = AuthManager('http://127.0.0.1:1');
    final restore = auth.loginWithToken(' fixture-token ');
    final check = auth.isAuthenticated();
    final token = auth.getToken();
    final failedRefresh = expectLater(
      auth.refreshToken(),
      throwsA(isA<AuthenticationError>()),
    );
    auth.dispose();

    await restore;
    expect(await check, isTrue);
    expect(await token, 'fixture-token');
    await failedRefresh;
    await expectLater(auth.getToken(), throwsA(isA<InternalError>()));
  }, skip: !Platform.environment.containsKey('MP_SDK_FFI_LIB_PATH'));
}
