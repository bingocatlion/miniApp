import 'package:test/test.dart';
import 'package:mp_sdk/mp_sdk.dart';

void main() {
  group('file transfer public API', () {
    test('exports queue task model and enums from package entrypoint', () {
      expect(AuthManager, isNotNull);
      expect(FileClient, isNotNull);
      expect(FileManager, isNotNull);
      expect(MessagingClient, isNotNull);

      final task = FileTransferTask.fromJson({
        'task_id': 'task-1',
        'kind': 'upload',
        'status': 'pending',
        'file_id': null,
        'filename': 'avatar.png',
        'local_path': null,
        'bucket': 'default',
        'total_bytes': 1024,
        'transferred_bytes': 0,
        'error_message': null,
        'failure_code': null,
        'dedupe_key': null,
        'created_at': 1000,
        'updated_at': 1000,
      });

      expect(task.taskId, 'task-1');
      expect(task.kind, FileTransferKind.upload);
      expect(task.status, FileTransferStatus.pending);
      expect(task.isTerminal, isFalse);
    });

    test('exposes task removal command for releasing retained transfer context',
        () {
      Future<void> removeViaPublicApi(FileManager manager) {
        return manager.removeTransfer('task-id');
      }

      expect(removeViaPublicApi, isA<Future<void> Function(FileManager)>());
    });

    test('parses numeric transfer task fields from FFI-compatible values', () {
      final task = FileTransferTask.fromJson({
        'task_id': 'task-2',
        'kind': 'download',
        'status': 'completed',
        'file_id': 'file-1',
        'filename': null,
        'local_path': '/tmp/file-1.bin',
        'bucket': 'default',
        'total_bytes': 2048.0,
        'transferred_bytes': '2048',
        'error_message': null,
        'failure_code': null,
        'dedupe_key': 'download:default:file-1',
        'created_at': '2000',
        'updated_at': 3000.0,
      });

      expect(task.kind, FileTransferKind.download);
      expect(task.status, FileTransferStatus.completed);
      expect(task.totalBytes, 2048);
      expect(task.transferredBytes, 2048);
      expect(task.createdAt, 2000);
      expect(task.updatedAt, 3000);
      expect(task.failureCode, isNull);
      expect(task.dedupeKey, 'download:default:file-1');
      expect(task.isTerminal, isTrue);
    });

    test('exposes transfer failure code for negative download cache', () {
      final task = FileTransferTask.fromJson({
        'task_id': 'task-3',
        'kind': 'download',
        'status': 'failed',
        'file_id': 'missing-file',
        'filename': null,
        'local_path': null,
        'bucket': 'default',
        'total_bytes': 0,
        'transferred_bytes': 0,
        'error_message': 'file not found',
        'failure_code': 'not_found',
        'dedupe_key': 'download:default:missing-file',
        'created_at': 4000,
        'updated_at': 5000,
      });

      expect(task.failureCode, 'not_found');
      expect(task.dedupeKey, 'download:default:missing-file');
      expect(task.isTerminal, isTrue);
    });

    test('exposes file runtime connection config and diagnostics models', () {
      final config = SdkConfig.fromMap({
        'apiEndpoint': 'https://api.example.test',
        'file_transfer_connections': {
          'max_connections_per_device': '8',
          'idle_timeout_ms': 15000.0,
          'request_timeout_ms': 120000,
        },
      });

      expect(config.fileTransferConnections.maxConnectionsPerDevice, 8);
      expect(config.fileTransferConnections.idleTimeoutMs, 15000);
      expect(config.fileTransferConnections.requestTimeoutMs, 120000);
      expect(config.toMap()['fileTransferConnections'], {
        'maxConnectionsPerDevice': 8,
        'idleTimeoutMs': 15000,
        'requestTimeoutMs': 120000,
      });

      final diagnostic = FileRuntimeDiagnostic.fromMap({
        'connection_id': 'file-conn-1',
        'reason': 'received_uk_updates',
      });

      expect(diagnostic.connectionId, 'file-conn-1');
      expect(diagnostic.reason, 'received_uk_updates');
      expect(diagnostic.toMap(), {
        'connectionId': 'file-conn-1',
        'reason': 'received_uk_updates',
      });
    });
  });
}
