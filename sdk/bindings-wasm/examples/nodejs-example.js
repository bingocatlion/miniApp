#!/usr/bin/env node

/**
 * Owl SDK WASM Node.js Example
 * 
 * This example demonstrates how to use the Owl SDK WebAssembly bindings
 * in a Node.js environment.
 */

const fs = require('fs').promises;
const path = require('path');

// Import the WASM module (adjust path as needed)
const { 
    SdkClient, 
    SdkConfig, 
    AuthManager, 
    FileManager, 
    MessagingClient,
    sdk_version,
    build_info,
    generate_uuid,
    format_file_size,
    current_timestamp
} = require('../pkg-nodejs/mp_sdk_wasm.js');

class MpSdkExample {
    constructor() {
        this.sdk = null;
        this.authManager = null;
        this.fileManager = null;
        this.messagingClient = null;
    }

    log(message) {
        const timestamp = new Date().toISOString();
        console.log(`[${timestamp}] ${message}`);
    }

    async initialize() {
        try {
            this.log('Initializing Owl SDK...');
            
            // Show version info
            this.log(`SDK Version: ${sdk_version()}`);
            this.log(`Build Info: ${JSON.stringify(build_info())}`);
            
            // Create SDK configuration
            const config = new SdkConfig('https://api.owl.example.com');
            config.set_cache_size_limit(100 * 1024 * 1024); // 100MB
            config.set_chunk_size(1024 * 1024); // 1MB
            config.set_enable_auto_retry(true);
            
            // Initialize SDK
            this.sdk = new SdkClient(config);
            await this.sdk.initialize();
            
            // Get managers
            this.authManager = this.sdk.get_auth_manager();
            this.fileManager = this.sdk.get_file_manager();
            this.messagingClient = this.sdk.get_messaging_client();
            
            // Set up messaging callbacks
            this.messagingClient.set_message_listener((message) => {
                this.log(`Received message from ${message.sender}: ${message.content}`);
            });
            
            this.messagingClient.set_connection_state_listener((state) => {
                this.log(`Connection state changed to: ${state}`);
            });
            
            this.log('SDK initialized successfully');
            return true;
        } catch (error) {
            this.log(`Failed to initialize SDK: ${error}`);
            return false;
        }
    }

    async demonstrateAuthentication() {
        this.log('\n=== Authentication Demo ===');
        
        try {
            // Check initial auth status
            const initialAuth = await this.authManager.is_authenticated();
            this.log(`Initial authentication status: ${initialAuth}`);
            
            // Attempt login (this will fail with demo credentials)
            try {
                await this.authManager.login('demo_user', 'demo_password');
                this.log('Login successful');
                
                const token = await this.authManager.get_token();
                if (token) {
                    this.log(`Auth token: ${token.substring(0, 20)}...`);
                }
            } catch (error) {
                this.log(`Login failed (expected): ${error}`);
            }
            
            // Check auth status after login attempt
            const finalAuth = await this.authManager.is_authenticated();
            this.log(`Final authentication status: ${finalAuth}`);
            
        } catch (error) {
            this.log(`Authentication demo error: ${error}`);
        }
    }

    async demonstrateFileOperations() {
        this.log('\n=== File Operations Demo ===');
        
        try {
            // Create a test file
            const testData = Buffer.from('Hello, Owl SDK! This is a test file.', 'utf8');
            const testFilename = `test_file_${generate_uuid()}.txt`;
            
            this.log(`Creating test file: ${testFilename} (${format_file_size(testData.length)})`);
            
            // Upload file with progress tracking
            const uploadProgressCallback = (current, total) => {
                const percentage = ((current / total) * 100).toFixed(1);
                process.stdout.write(`\rUpload progress: ${percentage}%`);
            };
            
            try {
                const fileId = await this.fileManager.upload_large_file(
                    new Uint8Array(testData),
                    testFilename,
                    uploadProgressCallback
                );
                console.log(); // New line after progress
                this.log(`File uploaded successfully. File ID: ${fileId}`);
                
                // Download the file back
                const downloadProgressCallback = (current, total) => {
                    const percentage = ((current / total) * 100).toFixed(1);
                    process.stdout.write(`\rDownload progress: ${percentage}%`);
                };
                
                const downloadedData = await this.fileManager.download_file(
                    fileId,
                    downloadProgressCallback
                );
                console.log(); // New line after progress
                
                this.log(`File downloaded successfully (${format_file_size(downloadedData.length)})`);
                
                // Verify data integrity
                const downloadedText = Buffer.from(downloadedData).toString('utf8');
                const originalText = testData.toString('utf8');
                
                if (downloadedText === originalText) {
                    this.log('✓ File integrity verified - upload/download successful');
                } else {
                    this.log('✗ File integrity check failed');
                }
                
            } catch (error) {
                console.log(); // New line after progress
                this.log(`File operation failed (expected): ${error}`);
            }
            
            // Check cache size
            try {
                const cacheSize = await this.fileManager.get_cache_size();
                this.log(`Current cache size: ${format_file_size(cacheSize)}`);
            } catch (error) {
                this.log(`Failed to get cache size: ${error}`);
            }
            
        } catch (error) {
            this.log(`File operations demo error: ${error}`);
        }
    }

    async demonstrateMessaging() {
        this.log('\n=== Messaging Demo ===');
        
        try {
            // Connect to messaging service
            try {
                await this.messagingClient.connect();
                this.log('Connected to messaging service');
            } catch (error) {
                this.log(`Connection failed (expected): ${error}`);
            }
            
            // Send a test message
            try {
                const peerUserId = '1002';
                await this.messagingClient.send_message(
                    'Hello from Node.js SDK!',
                    peerUserId
                );
                this.log('Message sent successfully');
            } catch (error) {
                this.log(`Message send failed (expected): ${error}`);
            }
            
            // Get scoped private message history through the hole-aware SDK API.
            try {
                const peerUserId = '1002';
                const messages = await this.messagingClient.get_message_history(10, peerUserId);
                this.log(`Retrieved ${messages.length} messages from scoped history`);
                
                messages.forEach((msg, index) => {
                    const timestamp = new Date(msg.timestamp).toISOString();
                    this.log(`  ${index + 1}. [${timestamp}] ${msg.sender} → ${msg.recipient}: ${msg.content}`);
                });
            } catch (error) {
                this.log(`Failed to get message history (expected): ${error}`);
            }
            
            // Disconnect
            try {
                await this.messagingClient.disconnect();
                this.log('Disconnected from messaging service');
            } catch (error) {
                this.log(`Disconnect failed: ${error}`);
            }
            
        } catch (error) {
            this.log(`Messaging demo error: ${error}`);
        }
    }

    async demonstrateUtilities() {
        this.log('\n=== Utilities Demo ===');
        
        try {
            // Generate UUIDs
            this.log('Generated UUIDs:');
            for (let i = 0; i < 3; i++) {
                this.log(`  ${generate_uuid()}`);
            }
            
            // Format file sizes
            this.log('\nFile size formatting:');
            const sizes = [512, 1024, 1536, 1048576, 1073741824, 1099511627776];
            sizes.forEach(size => {
                this.log(`  ${size} bytes = ${format_file_size(size)}`);
            });
            
            // Current timestamp
            this.log(`\nCurrent timestamp: ${current_timestamp()}`);
            this.log(`Current date: ${new Date(current_timestamp()).toISOString()}`);
            
        } catch (error) {
            this.log(`Utilities demo error: ${error}`);
        }
    }

    async performanceTest() {
        this.log('\n=== Performance Test ===');
        
        try {
            const iterations = 1000;
            const startTime = Date.now();
            
            // Test UUID generation performance
            this.log(`Generating ${iterations} UUIDs...`);
            const uuids = [];
            for (let i = 0; i < iterations; i++) {
                uuids.push(generate_uuid());
            }
            
            const endTime = Date.now();
            const duration = endTime - startTime;
            const rate = (iterations / duration * 1000).toFixed(2);
            
            this.log(`Generated ${iterations} UUIDs in ${duration}ms (${rate} UUIDs/sec)`);
            
            // Verify uniqueness
            const uniqueUuids = new Set(uuids);
            if (uniqueUuids.size === iterations) {
                this.log('✓ All UUIDs are unique');
            } else {
                this.log(`✗ Found ${iterations - uniqueUuids.size} duplicate UUIDs`);
            }
            
        } catch (error) {
            this.log(`Performance test error: ${error}`);
        }
    }

    async cleanup() {
        this.log('\n=== Cleanup ===');
        
        try {
            if (this.sdk) {
                await this.sdk.shutdown();
                this.log('SDK shutdown successfully');
            }
        } catch (error) {
            this.log(`Cleanup error: ${error}`);
        }
    }

    async run() {
        this.log('Starting Owl SDK Node.js Example');
        this.log('=====================================');
        
        const initialized = await this.initialize();
        if (!initialized) {
            this.log('Failed to initialize SDK, exiting');
            return;
        }
        
        await this.demonstrateAuthentication();
        await this.demonstrateFileOperations();
        await this.demonstrateMessaging();
        await this.demonstrateUtilities();
        await this.performanceTest();
        await this.cleanup();
        
        this.log('\n=====================================');
        this.log('Owl SDK Node.js Example Complete');
    }
}

// Run the example
if (require.main === module) {
    const example = new MpSdkExample();
    example.run().catch(error => {
        console.error('Example failed:', error);
        process.exit(1);
    });
}

module.exports = MpSdkExample;
