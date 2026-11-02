import 'types.dart' show StorageBackendType;

/// Configuration for the Owl SDK
class SdkConfig {
  /// Tenant/application scope used by SDK and Updates storage.
  final int appId;

  /// API endpoint URL
  final String apiEndpoint;
  
  /// Optional storage DIRECTORY (not a database file). The SDK creates it if
  /// missing and keeps `messaging_storage.db`, `updates_storage.db` and
  /// `file_cache/` inside it. A `.db`/`.sqlite` file path fails initialization
  /// with a configuration error ("storage_path must be a directory").
  /// `null` keeps the CWD-relative defaults.
  final String? storagePath;

  /// Preferred SDK storage backend.
  final StorageBackendType preferredStorageBackend;
  
  /// Cache size limit in bytes
  final int cacheSizeLimit;
  
  /// Chunk size for file operations in bytes
  final int chunkSize;
  
  /// Enable automatic retry for failed operations
  final bool enableAutoRetry;

  /// Create a new SDK configuration
  const SdkConfig({
    this.appId = 0,
    required this.apiEndpoint,
    this.storagePath,
    this.preferredStorageBackend = StorageBackendType.platformDefault,
    this.cacheSizeLimit = 100 * 1024 * 1024, // 100MB
    this.chunkSize = 1024 * 1024, // 1MB
    this.enableAutoRetry = true,
  });

  /// Create a configuration with default values
  factory SdkConfig.defaultConfig(String apiEndpoint) {
    return SdkConfig(apiEndpoint: apiEndpoint);
  }

  @override
  String toString() {
    return 'SdkConfig(appId: $appId, apiEndpoint: $apiEndpoint, '
        'storagePath: $storagePath, '
        'preferredStorageBackend: $preferredStorageBackend, '
        'cacheSizeLimit: $cacheSizeLimit, chunkSize: $chunkSize, '
        'enableAutoRetry: $enableAutoRetry)';
  }
}
