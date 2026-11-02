import React, { createContext, useContext, useEffect, useState, useCallback, ReactNode } from 'react'
import init, {
  SdkClient,
  SdkConfig,
  AuthManager,
  FileManager,
  MessagingClient,
  StorageManager,
  CacheManager,
  sdk_version,
  build_info,
  is_indexeddb_supported,
  is_web_workers_supported,
} from '@mp/sdk-wasm'

export interface LogEntry {
  timestamp: Date
  level: 'info' | 'warn' | 'error' | 'success'
  message: string
}

interface SDKContextType {
  sdk: SdkClient | null
  authManager: AuthManager | null
  fileManager: FileManager | null
  messagingClient: MessagingClient | null
  storageManager: StorageManager | null
  cacheManager: CacheManager | null
  isInitialized: boolean
  isInitializing: boolean
  error: string | null
  logs: LogEntry[]
  addLog: (level: LogEntry['level'], message: string) => void
  clearLogs: () => void
  version: string
  buildInfo: any
  capabilities: {
    indexedDB: boolean
    webWorkers: boolean
  }
}

const SDKContext = createContext<SDKContextType | null>(null)

export const useSDK = (): SDKContextType => {
  const context = useContext(SDKContext)
  if (!context) {
    throw new Error('useSDK must be used within a MpSdkProvider')
  }
  return context
}

interface MpSdkProviderProps {
  children: ReactNode
}

export const MpSdkProvider: React.FC<MpSdkProviderProps> = ({ children }) => {
  const [sdk, setSdk] = useState<SdkClient | null>(null)
  const [authManager, setAuthManager] = useState<AuthManager | null>(null)
  const [fileManager, setFileManager] = useState<FileManager | null>(null)
  const [messagingClient, setMessagingClient] = useState<MessagingClient | null>(null)
  const [storageManager, setStorageManager] = useState<StorageManager | null>(null)
  const [cacheManager, setCacheManager] = useState<CacheManager | null>(null)
  const [isInitialized, setIsInitialized] = useState(false)
  const [isInitializing, setIsInitializing] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [logs, setLogs] = useState<LogEntry[]>([])
  const [version, setVersion] = useState<string>('')
  const [buildInfo, setBuildInfo] = useState<any>(null)
  const [capabilities, setCapabilities] = useState({
    indexedDB: false,
    webWorkers: false,
  })

  const addLog = useCallback((level: LogEntry['level'], message: string) => {
    const logEntry: LogEntry = {
      timestamp: new Date(),
      level,
      message,
    }
    setLogs(prev => [...prev.slice(-99), logEntry]) // Keep last 100 logs
  }, [])

  const clearLogs = useCallback(() => {
    setLogs([])
  }, [])

  const initializeSDK = useCallback(async () => {
    if (isInitializing || isInitialized) return

    setIsInitializing(true)
    setError(null)
    addLog('info', 'Initializing Owl SDK...')

    try {
      // Initialize WASM module
      await init()
      addLog('success', 'WASM module initialized successfully')

      // Get version and build info
      const sdkVersion = sdk_version()
      const sdkBuildInfo = build_info()
      setVersion(sdkVersion)
      setBuildInfo(sdkBuildInfo)
      addLog('info', `SDK Version: ${sdkVersion}`)

      // Check capabilities
      const caps = {
        indexedDB: is_indexeddb_supported(),
        webWorkers: is_web_workers_supported(),
      }
      setCapabilities(caps)
      addLog('info', `IndexedDB supported: ${caps.indexedDB}`)
      addLog('info', `Web Workers supported: ${caps.webWorkers}`)

      // Create SDK configuration
      const config: SdkConfig = {
        api_endpoint: 'https://api.example.com',
        storage_path: 'mp_example', // IndexedDB name prefix (browser form of the storage dir)
        cache_size_limit: 100 * 1024 * 1024, // 100MB
        chunk_size: 1024 * 1024, // 1MB chunks
        enable_auto_retry: true,
      }

      // Create and initialize SDK client
      const client = new SdkClient(config)
      await client.initialize()
      setSdk(client)
      addLog('success', 'SDK client initialized')

      // Get component instances
      const auth = client.get_auth_manager()
      const files = client.get_file_manager()
      const messaging = client.get_messaging_client()
      const storage = client.get_storage_manager()
      
      setAuthManager(auth)
      setFileManager(files)
      setMessagingClient(messaging)
      setStorageManager(storage)
      addLog('success', 'SDK components initialized')

      // Initialize storage
      await storage.initialize()
      addLog('success', 'Storage initialized')

      // Create cache manager
      const cache = new CacheManager(50 * 1024 * 1024) // 50MB cache
      await cache.initialize()
      setCacheManager(cache)
      addLog('success', 'Cache manager initialized')

      // Set up messaging callbacks
      messaging.set_message_listener((message) => {
        addLog('info', `Received message from ${message.sender}: ${message.content}`)
      })

      messaging.set_connection_state_listener((state) => {
        addLog('info', `Connection state changed to: ${state}`)
      })

      setIsInitialized(true)
      addLog('success', 'Owl SDK fully initialized and ready!')

    } catch (err) {
      const errorMessage = err instanceof Error ? err.message : 'Unknown error occurred'
      setError(errorMessage)
      addLog('error', `SDK initialization failed: ${errorMessage}`)
      console.error('SDK initialization error:', err)
    } finally {
      setIsInitializing(false)
    }
  }, [isInitializing, isInitialized, addLog])

  useEffect(() => {
    initializeSDK()
  }, [initializeSDK])

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      if (sdk) {
        sdk.shutdown().catch(console.error)
      }
    }
  }, [sdk])

  const contextValue: SDKContextType = {
    sdk,
    authManager,
    fileManager,
    messagingClient,
    storageManager,
    cacheManager,
    isInitialized,
    isInitializing,
    error,
    logs,
    addLog,
    clearLogs,
    version,
    buildInfo,
    capabilities,
  }

  return (
    <SDKContext.Provider value={contextValue}>
      {children}
    </SDKContext.Provider>
  )
}