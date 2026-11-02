/**
 * TypeScript Example for Owl SDK WASM Bindings
 * 
 * This example demonstrates how to use the Owl SDK with full TypeScript support,
 * including authentication, file operations, messaging, and storage.
 */

import init, {
  SdkClient,
  SdkConfig,
  AuthManager,
  FileManager,
  MessagingClient,
  StorageManager,
  CacheManager,
  PerformanceTimer,
  Message,
  ConnectionState,
  ProgressCallback,
  MessageCallback,
  ConnectionStateCallback,
  sdk_version,
  build_info,
  generate_uuid,
  format_file_size,
  is_indexeddb_supported,
  is_web_workers_supported
} from '@mp/sdk-wasm';

// Configuration
const CONFIG: SdkConfig = {
  api_endpoint: 'https://api.example.com',
  storage_path: 'mp_example', // IndexedDB name prefix: mp_example, mp_example_updates
  cache_size_limit: 100 * 1024 * 1024, // 100MB
  chunk_size: 1024 * 1024, // 1MB chunks
  enable_auto_retry: true
};

class MpSdkExample {
  private client: SdkClient | null = null;
  private auth: AuthManager | null = null;
  private fileManager: FileManager | null = null;
  private messaging: MessagingClient | null = null;
  private storage: StorageManager | null = null;
  private cache: CacheManager | null = null;

  /**
   * Initialize the SDK and all components
   */
  async initialize(): Promise<void> {
    console.log('🚀 Initializing Owl SDK...');
    
    // Check environment capabilities
    this.checkEnvironmentCapabilities();
    
    // Initialize WASM module
    await init();
    console.log(`📦 SDK Version: ${sdk_version()}`);
    console.log('🔧 Build Info:', build_info());
    
    // Create and initialize SDK client
    this.client = new SdkClient(CONFIG);
    await this.client.initialize();
    
    // Get component instances
    this.auth = this.client.get_auth_manager();
    this.fileManager = this.client.get_file_manager();
    this.messaging = this.client.get_messaging_client();
    this.storage = this.client.get_storage_manager();
    this.cache = new CacheManager(50 * 1024 * 1024); // 50MB cache
    
    // Initialize storage and cache
    await this.storage.initialize();
    await this.cache.initialize();
    
    console.log('✅ SDK initialized successfully');
  }

  /**
   * Check environment capabilities
   */
  private checkEnvironmentCapabilities(): void {
    console.log('🔍 Environment Capabilities:');
    console.log(`  IndexedDB: ${is_indexeddb_supported() ? '✅' : '❌'}`);
    console.log(`  Web Workers: ${is_web_workers_supported() ? '✅' : '❌'}`);
  }

  /**
   * Demonstrate authentication functionality
   */
  async demonstrateAuthentication(): Promise<void> {
    if (!this.auth) throw new Error('Authentication manager not initialized');
    
    console.log('\n🔐 Authentication Demo');
    
    try {
      // Check initial authentication state
      const isAuthenticated = await this.auth.is_authenticated();
      console.log(`Initial auth state: ${isAuthenticated ? 'authenticated' : 'not authenticated'}`);
      
      if (!isAuthenticated) {
        // Login
        console.log('🔑 Logging in...');
        await this.auth.login('demo-user', 'demo-password');
        console.log('✅ Login successful');
        
        // Get token
        const token = await this.auth.get_token();
        console.log(`🎫 Token: ${token ? token.substring(0, 20) + '...' : 'null'}`);
      }
      
      // Refresh token
      console.log('🔄 Refreshing token...');
      await this.auth.refresh_token();
      console.log('✅ Token refreshed');
      
    } catch (error) {
      console.error('❌ Authentication error:', error);
    }
  }

  /**
   * Demonstrate file operations
   */
  async demonstrateFileOperations(): Promise<void> {
    if (!this.fileManager) throw new Error('File manager not initialized');
    
    console.log('\n📁 File Operations Demo');
    
    try {
      // Create sample file data
      const sampleData = new TextEncoder().encode('Hello, Owl SDK! This is a sample file.');
      const filename = `sample-${generate_uuid()}.txt`;
      
      console.log(`📤 Uploading file: ${filename} (${format_file_size(sampleData.length)})`);
      
      // Progress callback
      const progressCallback: ProgressCallback = (current: number, total: number) => {
        const percentage = ((current / total) * 100).toFixed(1);
        console.log(`  Progress: ${percentage}% (${format_file_size(current)}/${format_file_size(total)})`);
      };
      
      // Upload file
      const timer = new PerformanceTimer('file-upload');
      const fileId = await this.fileManager.upload_large_file(
        sampleData,
        filename,
        progressCallback
      );
      const uploadTime = timer.end();
      
      console.log(`✅ Upload completed in ${uploadTime}ms, File ID: ${fileId}`);
      
      // Download file
      console.log(`📥 Downloading file: ${fileId}`);
      const downloadTimer = new PerformanceTimer('file-download');
      const downloadedData = await this.fileManager.download_file(fileId, progressCallback);
      const downloadTime = downloadTimer.end();
      
      console.log(`✅ Download completed in ${downloadTime}ms`);
      console.log(`📄 Downloaded content: ${new TextDecoder().decode(downloadedData)}`);
      
      // Cache statistics
      const cacheSize = await this.fileManager.get_cache_size();
      console.log(`💾 Cache size: ${format_file_size(cacheSize)}`);
      
    } catch (error) {
      console.error('❌ File operation error:', error);
    }
  }

  /**
   * Demonstrate messaging functionality
   */
  async demonstrateMessaging(): Promise<void> {
    if (!this.messaging) throw new Error('Messaging client not initialized');
    
    console.log('\n💬 Messaging Demo');
    
    try {
      // Set up message listener
      const messageCallback: MessageCallback = (message: Message) => {
        console.log(`📨 New message from ${message.sender}: ${message.content}`);
        console.log(`   Timestamp: ${new Date(message.timestamp).toISOString()}`);
      };
      
      this.messaging.set_message_listener(messageCallback);
      
      // Set up connection state listener
      const connectionCallback: ConnectionStateCallback = (state: ConnectionState) => {
        console.log(`🔗 Connection state: ${state}`);
      };
      
      this.messaging.set_connection_state_listener(connectionCallback);
      
      // Connect
      console.log('🔌 Connecting to messaging service...');
      await this.messaging.connect();
      
      // Send a message
      const messageContent = `Hello from TypeScript! Time: ${new Date().toISOString()}`;
      console.log(`📤 Sending message: ${messageContent}`);
      const peerUserId = '1002';
      await this.messaging.send_message(messageContent, peerUserId);
      
      // Get scoped private message history through the hole-aware SDK API.
      console.log(`📜 Fetching private message history for ${peerUserId}...`);
      const history = await this.messaging.get_message_history(10, peerUserId);
      console.log(`📚 Retrieved ${history.length} messages from scoped history`);
      
      history.forEach((msg, index) => {
        console.log(`  ${index + 1}. [${new Date(msg.timestamp).toLocaleTimeString()}] ${msg.sender}: ${msg.content}`);
      });
      
    } catch (error) {
      console.error('❌ Messaging error:', error);
    }
  }

  /**
   * Demonstrate storage operations
   */
  async demonstrateStorage(): Promise<void> {
    if (!this.storage || !this.cache) throw new Error('Storage components not initialized');
    
    console.log('\n💾 Storage Demo');
    
    try {
      // Store user preferences
      const preferences = {
        theme: 'dark',
        language: 'en-US',
        notifications: true,
        lastLogin: new Date().toISOString()
      };
      
      console.log('💾 Storing user preferences...');
      await this.storage.store('user-data', 'preferences', preferences);
      
      // Store session data
      const sessionData = {
        sessionId: generate_uuid(),
        startTime: Date.now(),
        userAgent: navigator.userAgent
      };
      
      await this.storage.store('session-data', 'current', sessionData);
      
      // Retrieve data
      console.log('📖 Retrieving stored data...');
      const retrievedPrefs = await this.storage.retrieve('user-data', 'preferences');
      const retrievedSession = await this.storage.retrieve('session-data', 'current');
      
      console.log('👤 User preferences:', retrievedPrefs);
      console.log('🔐 Session data:', retrievedSession);
      
      // Cache operations
      console.log('🗄️ Cache operations...');
      const cacheKey = 'api-response-' + generate_uuid();
      const cacheData = {
        data: 'This is cached API response data',
        timestamp: Date.now(),
        ttl: 3600 // 1 hour
      };
      
      await this.cache.cache_with_expiry(cacheKey, cacheData, 3600);
      const cachedData = await this.cache.get(cacheKey);
      console.log('📦 Cached data:', cachedData);
      
      // Storage statistics
      const storageStats = await this.storage.get_storage_stats();
      const cacheStats = await this.cache.get_stats();
      
      console.log('📊 Storage statistics:', storageStats);
      console.log('📊 Cache statistics:', cacheStats);
      
      // Get all keys
      const userKeys = await this.storage.get_all_keys('user-data');
      console.log('🔑 User data keys:', userKeys);
      
    } catch (error) {
      console.error('❌ Storage error:', error);
    }
  }

  /**
   * Cleanup and shutdown
   */
  async cleanup(): Promise<void> {
    console.log('\n🧹 Cleaning up...');
    
    try {
      // Disconnect messaging
      if (this.messaging) {
        await this.messaging.disconnect();
      }
      
      // Clear cache
      if (this.cache) {
        await this.cache.clear();
      }
      
      // Shutdown SDK
      if (this.client) {
        await this.client.shutdown();
      }
      
      console.log('✅ Cleanup completed');
      
    } catch (error) {
      console.error('❌ Cleanup error:', error);
    }
  }

  /**
   * Run the complete demo
   */
  async runDemo(): Promise<void> {
    try {
      await this.initialize();
      await this.demonstrateAuthentication();
      await this.demonstrateFileOperations();
      await this.demonstrateMessaging();
      await this.demonstrateStorage();
    } catch (error) {
      console.error('❌ Demo error:', error);
    } finally {
      await this.cleanup();
    }
  }
}

// Run the demo
async function main() {
  console.log('🎯 Owl SDK TypeScript Example');
  console.log('================================\n');
  
  const demo = new MpSdkExample();
  await demo.runDemo();
  
  console.log('\n🎉 Demo completed!');
}

// Export for use in other modules
export { MpSdkExample, CONFIG };

// Run if this is the main module
if (typeof window !== 'undefined') {
  // Browser environment
  window.addEventListener('load', main);
} else if (typeof process !== 'undefined' && process.argv[1] === __filename) {
  // Node.js environment
  main().catch(console.error);
}
