# IndexedDB Storage Backend Implementation

## Overview

This document describes the comprehensive IndexedDB storage backend implementation for the Owl SDK WASM bindings. The implementation provides persistent storage capabilities for web browsers with proper error handling, data migration, versioning, and cross-browser compatibility.

## Features

### Core Features
- **Full IndexedDB Integration**: Complete implementation using web-sys IndexedDB APIs
- **Data Migration & Versioning**: Automatic database schema migration with version control
- **Error Handling**: Comprehensive error handling for all storage operations
- **Cross-Browser Compatibility**: Tested across different browsers and environments
- **Type Safety**: Rust-based implementation with WASM bindings for JavaScript

### Storage Operations
- **Basic CRUD**: Store, retrieve, delete, and clear operations
- **Batch Operations**: Efficient bulk operations for multiple items
- **Key Management**: Get all keys, count items, and storage statistics
- **Cache Management**: TTL-based caching with automatic expiry cleanup

### Advanced Features
- **Custom Configuration**: Configurable database schema with stores and indexes
- **Storage Statistics**: Real-time storage usage and performance metrics
- **Automatic Cleanup**: Expired cache entry cleanup and size limit enforcement
- **Transaction Support**: Proper IndexedDB transaction handling

## Architecture

### Core Components

#### 1. StorageManager
The main storage interface providing basic IndexedDB operations.

```rust
pub struct StorageManager {
    config: StorageConfig,
    db: Arc<Mutex<Option<IdbDatabase>>>,
    initialized: bool,
}
```

**Key Methods:**
- `initialize()` - Initialize the IndexedDB database
- `store(store_name, key, value)` - Store data
- `retrieve(store_name, key)` - Retrieve data
- `delete(store_name, key)` - Delete data
- `clear_store(store_name)` - Clear entire store
- `get_storage_stats()` - Get storage statistics
- `migrate(version)` - Migrate to new database version

#### 2. CacheManager
High-level cache management with TTL support.

```rust
pub struct CacheManager {
    storage: StorageManager,
    max_size: u64,
    cache_store: String,
}
```

**Key Methods:**
- `cache_with_expiry(key, data, ttl)` - Cache with expiration
- `cache(key, data)` - Cache without expiration
- `get(key)` - Get cached data (checks expiry)
- `cleanup_expired()` - Remove expired entries
- `enforce_size_limit()` - Enforce cache size limits

#### 3. BatchOperations
Efficient bulk operations for multiple items.

```rust
pub struct BatchOperations {
    storage: StorageManager,
}
```

**Key Methods:**
- `batch_store(store_name, items)` - Store multiple items
- `batch_retrieve(store_name, keys)` - Retrieve multiple items
- `batch_delete(store_name, keys)` - Delete multiple items

### Configuration System

#### StorageConfig
Defines the database schema and configuration.

```rust
pub struct StorageConfig {
    pub db_name: String,
    pub db_version: u32,
    pub stores: Vec<StoreConfig>,
    pub migration_enabled: bool,
}
```

#### StoreConfig
Defines individual object store configuration.

```rust
pub struct StoreConfig {
    pub name: String,
    pub key_path: Option<String>,
    pub auto_increment: bool,
    pub indexes: Vec<IndexConfig>,
}
```

#### IndexConfig
Defines index configuration for object stores.

```rust
pub struct IndexConfig {
    pub name: String,
    pub key_path: String,
    pub unique: bool,
    pub multi_entry: bool,
}
```

## Default Database Schema

The implementation creates a default database schema with the following stores:

### 1. Auth Store
- **Purpose**: Store authentication tokens and user session data
- **Key Path**: `id`
- **Indexes**: None

### 2. Files Store
- **Purpose**: Store file metadata and cached file data
- **Key Path**: `id`
- **Indexes**: 
  - `by_name` (on `name` field)
  - `by_timestamp` (on `timestamp` field)

### 3. Messages Store
- **Purpose**: Store messaging data and conversation history
- **Key Path**: `id`
- **Indexes**:
  - `by_sender` (on `sender` field)
  - `by_timestamp` (on `timestamp` field)

### 4. Cache Store
- **Purpose**: General-purpose caching with TTL support
- **Key Path**: `key`
- **Indexes**:
  - `by_expiry` (on `expiry` field)

## Usage Examples

### Basic Storage Operations

```javascript
import { StorageManager } from './pkg-web/mp_sdk_wasm.js';

// Initialize storage
const storage = new StorageManager("my_app_db");
await storage.initialize();

// Store data
const data = { message: "Hello World", timestamp: Date.now() };
await storage.store("cache", "my_key", data);

// Retrieve data
const retrieved = await storage.retrieve("cache", "my_key");
console.log(retrieved); // { message: "Hello World", timestamp: ... }

// Delete data
await storage.delete("cache", "my_key");

// Get all keys
const keys = await storage.get_all_keys("cache");
console.log(keys); // Array of keys

// Get storage statistics
const stats = await storage.get_storage_stats();
console.log(stats); // Storage usage statistics
```

### Cache Management with TTL

```javascript
import { CacheManager } from './pkg-web/mp_sdk_wasm.js';

// Initialize cache manager (1MB limit)
const cache = new CacheManager(1024 * 1024);
await cache.initialize();

// Cache with 60-second TTL
await cache.cache_with_expiry("temp_data", { value: "temporary" }, 60);

// Cache without expiry
await cache.cache("permanent_data", { value: "permanent" });

// Retrieve cached data (automatically checks expiry)
const data = await cache.get("temp_data");

// Clean up expired entries
const cleanedCount = await cache.cleanup_expired();
console.log(`Cleaned up ${cleanedCount} expired entries`);
```

### Batch Operations

```javascript
import { BatchOperations } from './pkg-web/mp_sdk_wasm.js';

const storage = new StorageManager("batch_db");
await storage.initialize();

const batchOps = new BatchOperations(storage);

// Batch store
const items = [
    { key: "item1", value: { data: "value1" } },
    { key: "item2", value: { data: "value2" } },
    { key: "item3", value: { data: "value3" } }
];
await batchOps.batch_store("cache", items);

// Batch retrieve
const keys = ["item1", "item2", "item3"];
const results = await batchOps.batch_retrieve("cache", keys);

// Batch delete
await batchOps.batch_delete("cache", keys);
```

### Custom Configuration

```javascript
import { StorageManager } from './pkg-web/mp_sdk_wasm.js';

// Custom database configuration
const customConfig = {
    db_name: "custom_app_db",
    db_version: 1,
    stores: [
        {
            name: "users",
            key_path: "id",
            auto_increment: false,
            indexes: [
                {
                    name: "by_email",
                    key_path: "email",
                    unique: true,
                    multi_entry: false
                },
                {
                    name: "by_role",
                    key_path: "role",
                    unique: false,
                    multi_entry: false
                }
            ]
        }
    ],
    migration_enabled: true
};

const storage = StorageManager.with_config(customConfig);
await storage.initialize();
```

## Error Handling

The implementation provides comprehensive error handling:

### Common Error Types
- **Database Initialization Errors**: IndexedDB not supported, permission denied
- **Transaction Errors**: Store not found, transaction aborted
- **Data Errors**: Serialization/deserialization failures
- **Version Errors**: Migration failures, version conflicts

### Error Handling Pattern

```javascript
try {
    await storage.store("cache", "key", data);
} catch (error) {
    console.error("Storage operation failed:", error);
    // Handle specific error types
    if (error.message.includes("not supported")) {
        // Handle IndexedDB not supported
    } else if (error.message.includes("quota")) {
        // Handle storage quota exceeded
    }
}
```

## Data Migration

The implementation supports automatic database migration:

### Migration Process
1. **Version Detection**: Compare current DB version with target version
2. **Schema Updates**: Create new stores and indexes as needed
3. **Data Migration**: Preserve existing data during schema changes
4. **Validation**: Verify migration success

### Migration Example

```javascript
// Migrate to version 2
await storage.migrate(2);

// Migration is automatic when initializing with higher version
const config = { ...existingConfig, db_version: 3 };
const storage = StorageManager.with_config(config);
await storage.initialize(); // Automatically migrates to version 3
```

## Performance Considerations

### Optimization Strategies
1. **Batch Operations**: Use batch operations for multiple items
2. **Index Usage**: Leverage indexes for efficient queries
3. **Transaction Reuse**: Minimize transaction overhead
4. **Data Size**: Keep individual items reasonably sized
5. **Cache Management**: Regular cleanup of expired entries

### Best Practices
- Use appropriate key paths for efficient lookups
- Create indexes for frequently queried fields
- Implement proper error handling and retry logic
- Monitor storage usage and implement cleanup strategies
- Use TTL for temporary data to prevent storage bloat

## Browser Compatibility

### Supported Browsers
- **Chrome**: 24+ (full support)
- **Firefox**: 16+ (full support)
- **Safari**: 10+ (full support)
- **Edge**: 12+ (full support)
- **Mobile Browsers**: iOS Safari 10+, Chrome Mobile 25+

### Feature Detection

```javascript
// Check IndexedDB support
if (!window.indexedDB) {
    console.error("IndexedDB not supported");
    // Fallback to alternative storage
}

// Check specific features
const hasTransactionMode = 'IdbTransactionMode' in window;
const hasObjectStoreParameters = 'IdbObjectStoreParameters' in window;
```

## Testing

### Test Coverage
- ✅ Basic CRUD operations
- ✅ Cache management with TTL
- ✅ Batch operations
- ✅ Storage statistics
- ✅ Data migration
- ✅ Error handling
- ✅ Cross-browser compatibility

### Running Tests

```bash
# Build WASM package
wasm-pack build --target web --out-dir pkg-web

# Open test file in browser
open test-indexeddb.html
```

### Test Results
The implementation has been tested across multiple browsers and scenarios:
- All basic operations work correctly
- TTL-based caching functions as expected
- Batch operations provide performance benefits
- Migration system handles version upgrades smoothly
- Error handling provides meaningful feedback

## Future Enhancements

### Planned Features
1. **Query System**: Advanced querying with filters and sorting
2. **Compression**: Data compression for large objects
3. **Encryption**: Client-side encryption for sensitive data
4. **Sync Support**: Synchronization with remote storage
5. **Performance Monitoring**: Detailed performance metrics
6. **LRU Eviction**: Least Recently Used cache eviction policy

### API Extensions
- Stream-based operations for large datasets
- Transaction-level operations
- Custom serialization/deserialization
- Storage quota management
- Background sync capabilities

## Conclusion

The IndexedDB storage backend provides a robust, feature-complete solution for persistent storage in web browsers. With comprehensive error handling, data migration support, and cross-browser compatibility, it serves as a solid foundation for the Owl SDK's storage requirements.

The implementation follows best practices for IndexedDB usage while providing a clean, type-safe API through WASM bindings. The modular architecture allows for easy extension and customization based on specific application needs.