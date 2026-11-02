import React, { useState, useEffect } from 'react'
import { Database, Save, Search, Trash2, BarChart3, Package } from 'lucide-react'
import { useSDK } from '../hooks/useSDK'
import { BatchOperations } from '@mp/sdk-wasm'

interface StorageItem {
  key: string
  value: any
  timestamp: Date
}

const StorageSection: React.FC = () => {
  const { storageManager, cacheManager, addLog } = useSDK()
  const [storeName, setStoreName] = useState('demo-store')
  const [key, setKey] = useState('')
  const [value, setValue] = useState('')
  const [retrievedValue, setRetrievedValue] = useState<any>(null)
  const [storageStats, setStorageStats] = useState<any>(null)
  const [cacheStats, setCacheStats] = useState<any>(null)
  const [allKeys, setAllKeys] = useState<string[]>([])
  const [storedItems, setStoredItems] = useState<StorageItem[]>([])
  const [ttlSeconds, setTtlSeconds] = useState<number>(300) // 5 minutes default

  const updateStats = async () => {
    if (!storageManager || !cacheManager) return

    try {
      const storage = await storageManager.get_storage_stats()
      setStorageStats(storage)
      
      const cache = await cacheManager.get_stats()
      setCacheStats(cache)
      
      addLog('info', 'Storage statistics updated')
    } catch (error) {
      addLog('error', `Failed to get storage stats: ${error}`)
    }
  }

  const updateKeys = async () => {
    if (!storageManager) return

    try {
      const keys = await storageManager.get_all_keys(storeName)
      setAllKeys(keys)
      addLog('info', `Retrieved ${keys.length} keys from ${storeName}`)
    } catch (error) {
      addLog('error', `Failed to get keys: ${error}`)
    }
  }

  useEffect(() => {
    updateStats()
    updateKeys()
  }, [storageManager, cacheManager, storeName])

  const handleStore = async () => {
    if (!storageManager || !key.trim() || !value.trim()) return

    try {
      let parsedValue: any
      try {
        parsedValue = JSON.parse(value)
      } catch {
        parsedValue = value // Use as string if not valid JSON
      }

      await storageManager.store(storeName, key, parsedValue)
      
      const newItem: StorageItem = {
        key,
        value: parsedValue,
        timestamp: new Date(),
      }
      setStoredItems(prev => {
        const filtered = prev.filter(item => item.key !== key)
        return [...filtered, newItem]
      })
      
      addLog('success', `Data stored successfully: ${storeName}[${key}]`)
      await updateStats()
      await updateKeys()
      setKey('')
      setValue('')
    } catch (error) {
      addLog('error', `Failed to store data: ${error}`)
    }
  }

  const handleRetrieve = async (targetKey?: string) => {
    if (!storageManager) return
    
    const keyToRetrieve = targetKey || key
    if (!keyToRetrieve.trim()) return

    try {
      const result = await storageManager.retrieve(storeName, keyToRetrieve)
      setRetrievedValue(result)
      
      if (result !== null && result !== undefined) {
        addLog('success', `Data retrieved: ${keyToRetrieve}`)
      } else {
        addLog('info', `No data found for key: ${keyToRetrieve}`)
      }
    } catch (error) {
      addLog('error', `Failed to retrieve data: ${error}`)
    }
  }

  const handleDelete = async (targetKey?: string) => {
    if (!storageManager) return
    
    const keyToDelete = targetKey || key
    if (!keyToDelete.trim()) return

    try {
      await storageManager.delete(storeName, keyToDelete)
      setStoredItems(prev => prev.filter(item => item.key !== keyToDelete))
      
      if (retrievedValue && key === keyToDelete) {
        setRetrievedValue(null)
      }
      
      addLog('success', `Data deleted: ${keyToDelete}`)
      await updateStats()
      await updateKeys()
    } catch (error) {
      addLog('error', `Failed to delete data: ${error}`)
    }
  }

  const handleClearStore = async () => {
    if (!storageManager) return

    try {
      await storageManager.clear_store(storeName)
      setStoredItems([])
      setAllKeys([])
      setRetrievedValue(null)
      
      addLog('success', `Store cleared: ${storeName}`)
      await updateStats()
    } catch (error) {
      addLog('error', `Failed to clear store: ${error}`)
    }
  }

  const handleCacheWithTTL = async () => {
    if (!cacheManager || !key.trim() || !value.trim()) return

    try {
      let parsedValue: any
      try {
        parsedValue = JSON.parse(value)
      } catch {
        parsedValue = value
      }

      await cacheManager.cache_with_expiry(key, parsedValue, ttlSeconds)
      addLog('success', `Data cached with TTL: ${key} (expires in ${ttlSeconds}s)`)
      await updateStats()
      setKey('')
      setValue('')
    } catch (error) {
      addLog('error', `Failed to cache data: ${error}`)
    }
  }

  const handleGetFromCache = async () => {
    if (!cacheManager || !key.trim()) return

    try {
      const result = await cacheManager.get(key)
      setRetrievedValue(result)
      
      if (result !== null && result !== undefined) {
        addLog('success', `Data retrieved from cache: ${key}`)
      } else {
        addLog('info', `No cached data found for key: ${key}`)
      }
    } catch (error) {
      addLog('error', `Failed to get cached data: ${error}`)
    }
  }

  const handleCleanupExpired = async () => {
    if (!cacheManager) return

    try {
      const result = await cacheManager.cleanup_expired()
      addLog('success', `Cleaned up expired cache entries: ${JSON.stringify(result)}`)
      await updateStats()
    } catch (error) {
      addLog('error', `Failed to cleanup expired cache: ${error}`)
    }
  }

  const handleBatchOperations = async () => {
    if (!storageManager) return

    try {
      const batch = new BatchOperations(storageManager)
      
      // Batch store test data
      const testItems = [
        { key: 'batch_test_1', value: { data: 'Test data 1', timestamp: Date.now() } },
        { key: 'batch_test_2', value: { data: 'Test data 2', timestamp: Date.now() } },
        { key: 'batch_test_3', value: { data: 'Test data 3', timestamp: Date.now() } },
      ]

      addLog('info', 'Testing batch store operations...')
      await batch.batch_store(storeName, testItems)
      addLog('success', 'Batch store completed')

      // Batch retrieve
      addLog('info', 'Testing batch retrieve operations...')
      const keys = testItems.map(item => item.key)
      const results = await batch.batch_retrieve(storeName, keys)
      addLog('success', `Batch retrieve completed: ${JSON.stringify(results)}`)

      await updateStats()
      await updateKeys()
    } catch (error) {
      addLog('error', `Batch operations failed: ${error}`)
    }
  }

  return (
    <div className="section">
      <h3>
        <Database size={20} />
        Storage Management
      </h3>
      
      <div className="grid">
        <div>
          <h4>Storage Operations</h4>
          
          <div className="form-group">
            <label htmlFor="storeName">Store Name</label>
            <input
              id="storeName"
              type="text"
              value={storeName}
              onChange={(e) => setStoreName(e.target.value)}
              placeholder="Enter store name"
            />
          </div>
          
          <div className="form-group">
            <label htmlFor="key">Key</label>
            <input
              id="key"
              type="text"
              value={key}
              onChange={(e) => setKey(e.target.value)}
              placeholder="Enter key"
            />
          </div>
          
          <div className="form-group">
            <label htmlFor="value">Value (JSON or string)</label>
            <textarea
              id="value"
              value={value}
              onChange={(e) => setValue(e.target.value)}
              placeholder='Enter value (e.g., {"name": "John", "age": 30})'
              rows={3}
            />
          </div>
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleStore}
              disabled={!key.trim() || !value.trim()}
            >
              <Save size={16} />
              Store Data
            </button>
            
            <button
              className="button secondary"
              onClick={() => handleRetrieve()}
              disabled={!key.trim()}
            >
              <Search size={16} />
              Retrieve
            </button>
            
            <button
              className="button danger"
              onClick={() => handleDelete()}
              disabled={!key.trim()}
            >
              <Trash2 size={16} />
              Delete
            </button>
          </div>
        </div>
        
        <div>
          <h4>Cache Operations</h4>
          
          <div className="form-group">
            <label htmlFor="ttl">TTL (seconds)</label>
            <input
              id="ttl"
              type="number"
              value={ttlSeconds}
              onChange={(e) => setTtlSeconds(parseInt(e.target.value) || 300)}
              placeholder="Time to live in seconds"
              min="1"
            />
          </div>
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleCacheWithTTL}
              disabled={!key.trim() || !value.trim()}
            >
              <Package size={16} />
              Cache with TTL
            </button>
            
            <button
              className="button secondary"
              onClick={handleGetFromCache}
              disabled={!key.trim()}
            >
              <Search size={16} />
              Get from Cache
            </button>
            
            <button
              className="button secondary"
              onClick={handleCleanupExpired}
            >
              <Trash2 size={16} />
              Cleanup Expired
            </button>
          </div>
        </div>
      </div>
      
      {retrievedValue !== null && retrievedValue !== undefined && (
        <div>
          <h4>Retrieved Data</h4>
          <div className="retrieved-data">
            <pre>{JSON.stringify(retrievedValue, null, 2)}</pre>
          </div>
        </div>
      )}
      
      <div className="grid">
        <div>
          <h4>Storage Statistics</h4>
          {storageStats ? (
            <div className="stats-display">
              <pre>{JSON.stringify(storageStats, null, 2)}</pre>
            </div>
          ) : (
            <p>Loading storage statistics...</p>
          )}
        </div>
        
        <div>
          <h4>Cache Statistics</h4>
          {cacheStats ? (
            <div className="stats-display">
              <pre>{JSON.stringify(cacheStats, null, 2)}</pre>
            </div>
          ) : (
            <p>Loading cache statistics...</p>
          )}
        </div>
      </div>
      
      <div>
        <h4>Store Keys ({allKeys.length})</h4>
        {allKeys.length === 0 ? (
          <p>No keys found in store.</p>
        ) : (
          <div className="keys-list">
            {allKeys.map((keyName) => (
              <div key={keyName} className="key-item">
                <span className="key-name">{keyName}</span>
                <div className="key-actions">
                  <button
                    className="button secondary small"
                    onClick={() => handleRetrieve(keyName)}
                  >
                    <Search size={12} />
                  </button>
                  <button
                    className="button danger small"
                    onClick={() => handleDelete(keyName)}
                  >
                    <Trash2 size={12} />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
      
      <div>
        <h4>Bulk Operations</h4>
        <div className="form-group">
          <button
            className="button"
            onClick={handleBatchOperations}
          >
            <BarChart3 size={16} />
            Test Batch Operations
          </button>
          
          <button
            className="button secondary"
            onClick={handleClearStore}
          >
            <Trash2 size={16} />
            Clear Store
          </button>
          
          <button
            className="button secondary"
            onClick={updateStats}
          >
            Refresh Stats
          </button>
        </div>
      </div>
      
      <div className="info-section">
        <h4>Storage Features</h4>
        <ul>
          <li><strong>IndexedDB Backend:</strong> Persistent browser storage</li>
          <li><strong>JSON Support:</strong> Store complex objects and primitives</li>
          <li><strong>TTL Caching:</strong> Time-based cache expiration</li>
          <li><strong>Batch Operations:</strong> Efficient bulk data operations</li>
          <li><strong>Statistics:</strong> Storage usage and performance metrics</li>
        </ul>
      </div>
    </div>
  )
}

export default StorageSection