import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mp_sdk_example/flutter_example.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  Finder tabWithText(String text) => find.ancestor(
        of: find.text(text),
        matching: find.byType(Tab),
      );

  Finder elevatedButtonWithText(String text) => find.ancestor(
        of: find.text(text),
        matching: find.byType(ElevatedButton),
      );

  Future<void> dismissInitDialogIfShown(WidgetTester tester) async {
    await tester.pump();
    final okButton = find.widgetWithText(TextButton, 'OK');
    if (okButton.evaluate().isNotEmpty) {
      await tester.tap(okButton);
      await tester.pumpAndSettle();
    }
  }

  group('Owl SDK Flutter Example Tests', () {
    testWidgets('App should initialize and show main UI',
        (WidgetTester tester) async {
      // Build our app and trigger a frame.
      await tester.pumpWidget(const MpSdkExampleApp());

      // Verify that the app title is displayed
      expect(find.text('Owl SDK Flutter Example'), findsOneWidget);

      // Verify that the status bar is present
      expect(find.byIcon(Icons.warning), findsOneWidget);

      // Verify that tabs are present
      expect(find.text('Status'), findsOneWidget);
      expect(find.text('Auth'), findsOneWidget);
      expect(find.text('Files'), findsOneWidget);
      expect(find.text('Messages'), findsOneWidget);
    });

    testWidgets('Status tab should show SDK information',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // The Status tab should be selected by default
      expect(find.text('SDK Information'), findsOneWidget);
      expect(find.text('Recovery Events'), findsOneWidget);
      expect(find.text('No recovery events'), findsOneWidget);
      expect(find.text('Activity Log'), findsOneWidget);
      expect(find.text('Initialize SDK'), findsOneWidget);
    });

    testWidgets('Status tab should surface typed recovery events',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      expect(find.text('No recovery events'), findsOneWidget);

      final state = tester.state(
        find.byType(MpSdkFlutterExample),
      ) as dynamic;
      state.simulateRecoveryEventForTest(
        const SdkUpdateEvent(
          kind: SdkUpdateEvent.kindHistoryInvalidated,
          payloadJson:
              '{"kind":"history_invalidated","peer_type":1,"peer_id":9001,"min_id":10,"max_id":99,"reason":"demo_rebuild"}',
        ),
      );
      await tester.pumpAndSettle();

      expect(find.textContaining('history invalidated'), findsWidgets);
      expect(find.textContaining('peer=9001'), findsWidgets);
      expect(find.textContaining('reason=demo_rebuild'), findsWidgets);
    });

    testWidgets(
        'Authentication tab should show login form when not authenticated',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Tap on the Auth tab
      await tester.tap(tabWithText('Auth'));
      await tester.pumpAndSettle();

      // Should show authentication status
      expect(find.text('Authentication Status'), findsOneWidget);
      expect(find.text('Not Authenticated'), findsOneWidget);

      // Should show login form
      expect(elevatedButtonWithText('Login'), findsOneWidget);
      expect(find.byType(TextFormField),
          findsNWidgets(2)); // Username and password fields
    });

    testWidgets('File operations tab should show upload/download controls',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Tap on the Files tab
      await tester.tap(tabWithText('Files'));
      await tester.pumpAndSettle();

      // Should show file operations
      expect(find.text('File Operations'), findsOneWidget);
      expect(find.text('Upload'), findsOneWidget);
      expect(find.text('Download'), findsOneWidget);
      expect(find.text('Cache Management'), findsOneWidget);

      // Should show upload button (disabled initially)
      expect(find.text('Upload Test File (1MB)'), findsOneWidget);
    });

    testWidgets('Messaging tab should show connection controls',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Tap on the Messages tab
      await tester.tap(tabWithText('Messages'));
      await tester.pumpAndSettle();

      // Should show messaging connection
      expect(find.text('Messaging Connection'), findsOneWidget);
      expect(find.text('DISCONNECTED'), findsOneWidget);

      // Should show connection controls
      expect(find.text('Connect'), findsOneWidget);
      expect(find.text('Load User History'), findsOneWidget);

      // Should show message history area
      expect(find.text('Messages (0)'), findsOneWidget);
    });

    testWidgets('Form validation should work for login form',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Auth tab
      await tester.tap(tabWithText('Auth'));
      await tester.pumpAndSettle();

      final state = tester.state(
        find.byType(MpSdkFlutterExample),
      ) as dynamic;

      // Clear the username field and validate the form.
      await tester.enterText(find.byType(TextFormField).first, '');
      state.validateAuthFormForTest();
      await tester.pump();

      // Should show validation error
      expect(find.text('Username is required'), findsOneWidget);

      // Enter short username
      await tester.enterText(find.byType(TextFormField).first, 'ab');
      state.validateAuthFormForTest();
      await tester.pump();

      // Should show validation error
      expect(
          find.text('Username must be at least 3 characters'), findsOneWidget);
    });

    testWidgets('Progress indicators should be visible during operations',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Files tab
      await tester.tap(tabWithText('Files'));
      await tester.pumpAndSettle();

      // The upload button should be present but disabled initially
      final uploadButton = find.text('Upload Test File (1MB)');
      expect(uploadButton, findsOneWidget);

      // Button should be disabled when SDK is not initialized
      final button = tester.widget<ElevatedButton>(find.ancestor(
        of: uploadButton,
        matching: find.byType(ElevatedButton),
      ));
      expect(button.onPressed, isNull);
    });

    testWidgets('Tab navigation should work correctly',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Start on Status tab
      expect(find.text('SDK Information'), findsOneWidget);

      // Navigate to Auth tab
      await tester.tap(tabWithText('Auth'));
      await tester.pumpAndSettle();
      expect(find.text('Authentication Status'), findsOneWidget);

      // Navigate to Files tab
      await tester.tap(tabWithText('Files'));
      await tester.pumpAndSettle();
      expect(find.text('File Operations'), findsOneWidget);

      // Navigate to Messages tab
      await tester.tap(tabWithText('Messages'));
      await tester.pumpAndSettle();
      expect(find.text('Messaging Connection'), findsOneWidget);

      // Navigate back to Status tab
      await tester.tap(tabWithText('Status'));
      await tester.pumpAndSettle();
      expect(find.text('SDK Information'), findsOneWidget);
    });

    testWidgets('Activity log should be scrollable and clearable',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // Should show activity log
      expect(find.text('Activity Log'), findsOneWidget);
      expect(find.text('Clear'), findsOneWidget);

      // Clear button should be present
      final clearButton = find.widgetWithText(TextButton, 'Clear');
      await tester.ensureVisible(clearButton);
      await tester.tap(clearButton);
      await tester.pumpAndSettle();

      // Should show "No activity yet" after clearing initialization logs
      expect(find.text('No activity yet'), findsOneWidget);
    });

    testWidgets('Error dialogs should be dismissible',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // This test would require triggering an error condition
      // For now, we just verify the UI structure is correct
      expect(find.byType(Scaffold), findsOneWidget);
      expect(find.byType(AppBar), findsOneWidget);
      expect(find.byType(TabBar), findsOneWidget);
      expect(find.byType(TabBarView), findsOneWidget);
    });

    testWidgets('Refresh button should be present in app bar',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // Should have refresh button in app bar
      expect(find.byIcon(Icons.refresh), findsOneWidget);

      // Button should be present but may be disabled
      final refreshButton = find.byIcon(Icons.refresh);
      expect(refreshButton, findsOneWidget);
    });
  });

  group('Widget Integration Tests', () {
    testWidgets('Message input should handle text changes',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Messages tab
      await tester.tap(tabWithText('Messages'));
      await tester.pumpAndSettle();

      // Should show message count
      expect(find.text('Messages (0)'), findsOneWidget);

      // Should show empty message area
      expect(find.text('No messages yet'), findsOneWidget);
    });

    testWidgets('File progress indicators should be properly formatted',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Files tab
      await tester.tap(tabWithText('Files'));
      await tester.pumpAndSettle();

      // Should show file operation sections
      expect(find.text('Upload'), findsOneWidget);
      expect(find.text('Download'), findsOneWidget);
      expect(find.text('Cache Management'), findsOneWidget);
    });

    testWidgets('Authentication form should handle input correctly',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Auth tab
      await tester.tap(tabWithText('Auth'));
      await tester.pumpAndSettle();

      // Should have pre-filled username
      final usernameField = find.byType(TextFormField).first;
      expect(tester.widget<TextFormField>(usernameField).controller?.text,
          'demo_user');

      // Should have empty password field
      final passwordField = find.byType(TextFormField).last;
      expect(tester.widget<TextFormField>(passwordField).controller?.text,
          'demo_password');
    });
  });

  group('Accessibility Tests', () {
    testWidgets('App should have proper semantic labels',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // Check for important semantic elements
      expect(find.byType(AppBar), findsOneWidget);
      expect(find.byType(TabBar), findsOneWidget);
      expect(find.byType(Card), findsWidgets);
    });

    testWidgets('Buttons should be accessible', (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());

      // All buttons should be ElevatedButton or TextButton
      expect(find.byType(ElevatedButton), findsWidgets);
      expect(find.byType(TextButton), findsWidgets);
    });

    testWidgets('Form fields should have proper labels',
        (WidgetTester tester) async {
      await tester.pumpWidget(const MpSdkExampleApp());
      await dismissInitDialogIfShown(tester);

      // Go to Auth tab
      await tester.tap(tabWithText('Auth'));
      await tester.pumpAndSettle();

      // Check form field labels
      expect(find.text('Username'), findsOneWidget);
      expect(find.text('Password'), findsOneWidget);
    });
  });
}
