#!/usr/bin/env dart

/// Test runner for Owl SDK Dart examples
/// 
/// This script runs all the example applications and tests to demonstrate
/// the SDK functionality and verify that everything is working correctly.

import 'dart:io';

void main(List<String> args) async {
  print('Owl SDK Dart Examples Test Runner');
  print('=====================================');
  print('');

  final examples = [
    ExampleTest(
      name: 'Pure Dart Tests',
      description: 'Run pure Dart unit tests',
      command: 'dart',
      arguments: ['test', 'test/dart_only_test.dart'],
    ),
    ExampleTest(
      name: 'SDK Tests',
      description: 'Run comprehensive SDK tests (excluding Flutter-specific)',
      command: 'dart',
      arguments: ['test', 'test/sdk_test.dart', '--exclude-tags', 'flutter'],
    ),
    ExampleTest(
      name: 'Example Tests',
      description: 'Run example application tests',
      command: 'dart',
      arguments: ['test', 'test/example_test.dart'],
    ),
    ExampleTest(
      name: 'Dart Example',
      description: 'Run pure Dart example application',
      command: 'dart',
      arguments: ['run', 'example/dart_example.dart'],
    ),
    ExampleTest(
      name: 'Comprehensive Example',
      description: 'Run comprehensive example with all features',
      command: 'dart',
      arguments: ['run', 'example/comprehensive_example.dart'],
    ),
  ];

  int passed = 0;
  int failed = 0;

  for (final example in examples) {
    print('Running: ${example.name}');
    print('Description: ${example.description}');
    print('Command: ${example.command} ${example.arguments.join(' ')}');
    print('');

    final stopwatch = Stopwatch()..start();
    
    try {
      final result = await Process.run(
        example.command,
        example.arguments,
        workingDirectory: '.',
      );

      stopwatch.stop();

      if (result.exitCode == 0) {
        print('✅ PASSED (${stopwatch.elapsedMilliseconds}ms)');
        passed++;
        
        // Show last few lines of output for successful runs
        final lines = result.stdout.toString().trim().split('\n');
        if (lines.length > 3) {
          print('   Last output: ${lines.takeLast(2).join(' | ')}');
        }
      } else {
        print('❌ FAILED (${stopwatch.elapsedMilliseconds}ms)');
        print('   Exit code: ${result.exitCode}');
        failed++;
        
        // Show error output
        if (result.stderr.toString().isNotEmpty) {
          final errorLines = result.stderr.toString().trim().split('\n');
          print('   Error: ${errorLines.take(3).join(' | ')}');
        }
      }
    } catch (e) {
      stopwatch.stop();
      print('❌ ERROR (${stopwatch.elapsedMilliseconds}ms)');
      print('   Exception: $e');
      failed++;
    }

    print('');
    print('-' * 60);
    print('');
  }

  // Summary
  print('Test Summary');
  print('============');
  print('Total examples: ${examples.length}');
  print('Passed: $passed');
  print('Failed: $failed');
  print('Success rate: ${((passed / examples.length) * 100).toStringAsFixed(1)}%');
  print('');

  if (failed == 0) {
    print('🎉 All examples passed successfully!');
    print('');
    print('The Owl SDK Dart bindings are working correctly.');
    print('You can now use the SDK in your Dart and Flutter applications.');
  } else {
    print('⚠️  Some examples failed. Please check the output above.');
    exit(1);
  }
}

class ExampleTest {
  final String name;
  final String description;
  final String command;
  final List<String> arguments;

  ExampleTest({
    required this.name,
    required this.description,
    required this.command,
    required this.arguments,
  });
}

extension ListExtension<T> on List<T> {
  List<T> takeLast(int count) {
    if (count >= length) return this;
    return sublist(length - count);
  }
}