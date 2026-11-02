/**
 * Enhanced TypeScript definitions for Owl SDK Messaging
 * 
 * This file provides additional type safety and convenience types
 * for the WASM messaging client bindings.
 */

import {
  WasmUnifiedMessagingClient,
  WasmMessagingClientConfig,
  WasmConnectionState,
  WasmMessage,
  WasmClientStats,
  WasmClientDeviceInfo,
} from '../pkg/mp_sdk_wasm';

// ============= Enhanced Types =============

export interface MessagingClientOptions {
  serverUrl: string;
  connectionTimeoutMs?: number;
  heartbeatIntervalMs?: number;
  maxRetryAttempts?: number;
  retryDelayMs?: number;
  debugLogging?: boolean;
  deviceName?: string;
  userAgent?: string;
}

export interface MessageData {
  id: number;
  fromUser: number;
  toUser: number;
  content: string;
  timestamp: Date;
  messageType: number;
  isRead: boolean;
}

export interface ClientStatsData {
  messagesSent: number;
  messagesReceived: number;
  uptimeMs: number;
  reconnectAttempts: number;
  lastConnected?: Date;
  connectionState: WasmConnectionState;
}

export interface DeviceInfoData {
  deviceId: number;
  userId: number;
  deviceName: string;
  platform: string;
  isActive: boolean;
  lastSeen: Date;
}

export interface ConnectionStateChangeEvent {
  previousState: WasmConnectionState;
  currentState: WasmConnectionState;
  timestamp: Date;
}

export interface MessageReceivedEvent {
  message: MessageData;
  timestamp: Date;
}

// ============= Event Handlers =============

export type ConnectionStateChangeHandler = (event: ConnectionStateChangeEvent) => void;
export type MessageReceivedHandler = (event: MessageReceivedEvent) => void;
export type ErrorHandler = (error: Error) => void;

// ============= Enhanced Messaging Client =============

export class EnhancedMessagingClient {
  private client: WasmUnifiedMessagingClient;
  private connectionStateHandlers: Set<ConnectionStateChangeHandler> = new Set();
  private messageHandlers: Set<MessageReceivedHandler> = new Set();
  private errorHandlers: Set<ErrorHandler> = new Set();
  private previousState: WasmConnectionState = WasmConnectionState.Disconnected;
  private messagePollingInterval?: number;
  private statsPollingInterval?: number;

  constructor(client: WasmUnifiedMessagingClient) {
    this.client = client;
  }

  // ============= Static Factory =============

  static async create(options: MessagingClientOptions): Promise<EnhancedMessagingClient> {
    const client = new WasmUnifiedMessagingClient();
    const config = new WasmMessagingClientConfig(options.serverUrl);
    
    if (options.connectionTimeoutMs !== undefined) {
      config.connection_timeout_ms = BigInt(options.connectionTimeoutMs);
    }
    if (options.heartbeatIntervalMs !== undefined) {
      config.heartbeat_interval_ms = BigInt(options.heartbeatIntervalMs);
    }
    if (options.maxRetryAttempts !== undefined) {
      config.max_retry_attempts = options.maxRetryAttempts;
    }
    if (options.retryDelayMs !== undefined) {
      config.retry_delay_ms = BigInt(options.retryDelayMs);
    }
    if (options.debugLogging !== undefined) {
      config.debug_logging = options.debugLogging;
    }
    if (options.deviceName !== undefined) {
      config.device_name = options.deviceName;
    }
    if (options.userAgent !== undefined) {
      config.user_agent = options.userAgent;
    }

    await client.initialize(config);
    return new EnhancedMessagingClient(client);
  }

  // ============= Connection Management =============

  async connect(serverUrl: string): Promise<void> {
    try {
      await this.client.connect(serverUrl);
      this.notifyConnectionStateChange();
      this.startPolling();
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  async disconnect(): Promise<void> {
    try {
      this.stopPolling();
      await this.client.disconnect();
      this.notifyConnectionStateChange();
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  async authenticate(userId: number, credentials: string): Promise<void> {
    try {
      await this.client.authenticate(BigInt(userId), credentials);
      this.notifyConnectionStateChange();
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  // ============= Messaging =============

  async sendMessage(toUser: number, content: string): Promise<number> {
    try {
      const messageId = await this.client.sendMessage(BigInt(toUser), content);
      return Number(messageId);
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  async receiveMessages(): Promise<MessageData[]> {
    try {
      const messages = await this.client.receiveMessages();
      const messageData = messages.map(this.convertMessage);
      
      // Notify handlers
      messageData.forEach(message => {
        this.notifyMessageReceived(message);
      });
      
      return messageData;
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  async getMessageHistory(userId: number, limit: number = 50): Promise<MessageData[]> {
    try {
      const messages = await this.client.getMessageHistory(BigInt(userId), limit);
      return messages.map(this.convertMessage);
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  // ============= Status and Info =============

  getConnectionState(): WasmConnectionState {
    return this.client.getConnectionState();
  }

  async getStats(): Promise<ClientStatsData> {
    try {
      const stats = await this.client.getStats();
      return {
        messagesSent: Number(stats.messages_sent),
        messagesReceived: Number(stats.messages_received),
        uptimeMs: Number(stats.uptime_ms),
        reconnectAttempts: stats.reconnect_attempts,
        lastConnected: stats.last_connected ? new Date(Number(stats.last_connected)) : undefined,
        connectionState: stats.connection_state,
      };
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  async getDeviceInfo(): Promise<DeviceInfoData> {
    try {
      const info = await this.client.getDeviceInfo();
      return {
        deviceId: Number(info.device_id),
        userId: Number(info.user_id),
        deviceName: info.device_name,
        platform: info.platform,
        isActive: info.is_active,
        lastSeen: new Date(Number(info.last_seen)),
      };
    } catch (error) {
      this.notifyError(error as Error);
      throw error;
    }
  }

  // ============= Event Handling =============

  onConnectionStateChange(handler: ConnectionStateChangeHandler): () => void {
    this.connectionStateHandlers.add(handler);
    return () => this.connectionStateHandlers.delete(handler);
  }

  onMessageReceived(handler: MessageReceivedHandler): () => void {
    this.messageHandlers.add(handler);
    return () => this.messageHandlers.delete(handler);
  }

  onError(handler: ErrorHandler): () => void {
    this.errorHandlers.add(handler);
    return () => this.errorHandlers.delete(handler);
  }

  // ============= Polling Management =============

  startPolling(messageInterval: number = 1000, statsInterval: number = 5000): void {
    this.stopPolling();
    
    // Poll for new messages
    this.messagePollingInterval = window.setInterval(async () => {
      try {
        await this.receiveMessages();
      } catch (error) {
        // Polling errors are handled by the receiveMessages method
      }
    }, messageInterval);

    // Poll for stats updates
    this.statsPollingInterval = window.setInterval(() => {
      this.notifyConnectionStateChange();
    }, statsInterval);
  }

  stopPolling(): void {
    if (this.messagePollingInterval) {
      clearInterval(this.messagePollingInterval);
      this.messagePollingInterval = undefined;
    }
    if (this.statsPollingInterval) {
      clearInterval(this.statsPollingInterval);
      this.statsPollingInterval = undefined;
    }
  }

  // ============= Cleanup =============

  dispose(): void {
    this.stopPolling();
    this.connectionStateHandlers.clear();
    this.messageHandlers.clear();
    this.errorHandlers.clear();
    this.client.free();
  }

  // ============= Private Methods =============

  private convertMessage(message: WasmMessage): MessageData {
    return {
      id: Number(message.id),
      fromUser: Number(message.from_user),
      toUser: Number(message.to_user),
      content: message.content,
      timestamp: new Date(Number(message.timestamp)),
      messageType: message.message_type,
      isRead: message.is_read,
    };
  }

  private notifyConnectionStateChange(): void {
    const currentState = this.getConnectionState();
    if (currentState !== this.previousState) {
      const event: ConnectionStateChangeEvent = {
        previousState: this.previousState,
        currentState,
        timestamp: new Date(),
      };
      
      this.connectionStateHandlers.forEach(handler => {
        try {
          handler(event);
        } catch (error) {
          console.error('Error in connection state change handler:', error);
        }
      });
      
      this.previousState = currentState;
    }
  }

  private notifyMessageReceived(message: MessageData): void {
    const event: MessageReceivedEvent = {
      message,
      timestamp: new Date(),
    };
    
    this.messageHandlers.forEach(handler => {
      try {
        handler(event);
      } catch (error) {
        console.error('Error in message received handler:', error);
      }
    });
  }

  private notifyError(error: Error): void {
    this.errorHandlers.forEach(handler => {
      try {
        handler(error);
      } catch (handlerError) {
        console.error('Error in error handler:', handlerError);
      }
    });
  }
}

// ============= Utility Functions =============

export function formatConnectionState(state: WasmConnectionState): string {
  switch (state) {
    case WasmConnectionState.Disconnected:
      return 'Disconnected';
    case WasmConnectionState.Connecting:
      return 'Connecting';
    case WasmConnectionState.Connected:
      return 'Connected';
    case WasmConnectionState.Authenticated:
      return 'Authenticated';
    case WasmConnectionState.Reconnecting:
      return 'Reconnecting';
    case WasmConnectionState.Failed:
      return 'Failed';
    default:
      return 'Unknown';
  }
}

export function isConnectedState(state: WasmConnectionState): boolean {
  return state === WasmConnectionState.Connected || 
         state === WasmConnectionState.Authenticated;
}

export function isAuthenticatedState(state: WasmConnectionState): boolean {
  return state === WasmConnectionState.Authenticated;
}

export function formatUptime(uptimeMs: number): string {
  const seconds = Math.floor(uptimeMs / 1000);
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  const days = Math.floor(hours / 24);

  if (days > 0) {
    return `${days}d ${hours % 24}h ${minutes % 60}m`;
  } else if (hours > 0) {
    return `${hours}h ${minutes % 60}m ${seconds % 60}s`;
  } else if (minutes > 0) {
    return `${minutes}m ${seconds % 60}s`;
  } else {
    return `${seconds}s`;
  }
}

// ============= Re-exports =============

export {
  WasmUnifiedMessagingClient,
  WasmMessagingClientConfig,
  WasmConnectionState,
  WasmMessage,
  WasmClientStats,
  WasmClientDeviceInfo,
};