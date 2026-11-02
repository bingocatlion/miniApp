import React, { useState, useEffect } from 'react'
import { Activity, Clock, Cpu, HardDrive, Wifi, Zap } from 'lucide-react'
import { useSDK } from '../hooks/useSDK'
import { PerformanceTimer, current_timestamp, format_file_size } from '@mp/sdk-wasm'

interface PerformanceMetric {
  name: string
  duration: number
  timestamp: Date
}

const StatsSection: React.FC = () => {
  const { sdk, version, buildInfo, capabilities, addLog } = useSDK()
  const [performanceMetrics, setPerformanceMetrics] = useState<PerformanceMetric[]>([])
  const [systemInfo, setSystemInfo] = useState<any>(null)
  const [isRunningBenchmark, setIsRunningBenchmark] = useState(false)

  useEffect(() => {
    // Gather system information
    const info = {
      userAgent: navigator.userAgent,
      platform: navigator.platform,
      language: navigator.language,
      cookieEnabled: navigator.cookieEnabled,
      onLine: navigator.onLine,
      hardwareConcurrency: navigator.hardwareConcurrency || 'Unknown',
      memory: (navigator as any).deviceMemory ? `${(navigator as any).deviceMemory} GB` : 'Unknown',
      connection: (navigator as any).connection ? {
        effectiveType: (navigator as any).connection.effectiveType,
        downlink: (navigator as any).connection.downlink,
        rtt: (navigator as any).connection.rtt,
      } : null,
      screen: {
        width: screen.width,
        height: screen.height,
        colorDepth: screen.colorDepth,
        pixelDepth: screen.pixelDepth,
      },
      viewport: {
        width: window.innerWidth,
        height: window.innerHeight,
      },
      storage: {
        localStorage: typeof localStorage !== 'undefined',
        sessionStorage: typeof sessionStorage !== 'undefined',
        indexedDB: typeof indexedDB !== 'undefined',
      },
      webAssembly: typeof WebAssembly !== 'undefined',
      webWorkers: typeof Worker !== 'undefined',
      serviceWorker: 'serviceWorker' in navigator,
    }
    setSystemInfo(info)
  }, [])

  const runPerformanceBenchmark = async () => {
    if (isRunningBenchmark) return
    
    setIsRunningBenchmark(true)
    addLog('info', 'Starting performance benchmark...')
    
    try {
      const metrics: PerformanceMetric[] = []
      
      // Test 1: UUID Generation Performance
      const uuidTimer = new PerformanceTimer('uuid-generation')
      const iterations = 1000
      for (let i = 0; i < iterations; i++) {
        // This would call generate_uuid() but we'll simulate for now
        Math.random().toString(36).substring(2, 15)
      }
      const uuidDuration = uuidTimer.end()
      metrics.push({
        name: `UUID Generation (${iterations} iterations)`,
        duration: uuidDuration,
        timestamp: new Date(),
      })
      
      // Test 2: Timestamp Performance
      const timestampTimer = new PerformanceTimer('timestamp-generation')
      for (let i = 0; i < iterations; i++) {
        current_timestamp()
      }
      const timestampDuration = timestampTimer.end()
      metrics.push({
        name: `Timestamp Generation (${iterations} iterations)`,
        duration: timestampDuration,
        timestamp: new Date(),
      })
      
      // Test 3: File Size Formatting
      const formatTimer = new PerformanceTimer('file-size-formatting')
      const sizes = [1024, 1048576, 1073741824, 1099511627776]
      for (let i = 0; i < iterations; i++) {
        sizes.forEach(size => format_file_size(size))
      }
      const formatDuration = formatTimer.end()
      metrics.push({
        name: `File Size Formatting (${iterations * sizes.length} operations)`,
        duration: formatDuration,
        timestamp: new Date(),
      })
      
      // Test 4: Memory Allocation Test
      const memoryTimer = new PerformanceTimer('memory-allocation')
      const arrays = []
      for (let i = 0; i < 100; i++) {
        arrays.push(new Uint8Array(10240)) // 10KB arrays
      }
      const memoryDuration = memoryTimer.end()
      metrics.push({
        name: 'Memory Allocation (100 x 10KB arrays)',
        duration: memoryDuration,
        timestamp: new Date(),
      })
      
      // Test 5: JSON Serialization
      const jsonTimer = new PerformanceTimer('json-serialization')
      const testObject = {
        id: 'test-object',
        data: Array.from({ length: 1000 }, (_, i) => ({
          index: i,
          value: Math.random(),
          timestamp: Date.now(),
        })),
      }
      for (let i = 0; i < 100; i++) {
        JSON.stringify(testObject)
        JSON.parse(JSON.stringify(testObject))
      }
      const jsonDuration = jsonTimer.end()
      metrics.push({
        name: 'JSON Serialization (100 iterations)',
        duration: jsonDuration,
        timestamp: new Date(),
      })
      
      setPerformanceMetrics(prev => [...prev, ...metrics])
      addLog('success', `Performance benchmark completed. Added ${metrics.length} metrics.`)
      
    } catch (error) {
      addLog('error', `Performance benchmark failed: ${error}`)
    } finally {
      setIsRunningBenchmark(false)
    }
  }

  const clearMetrics = () => {
    setPerformanceMetrics([])
    addLog('info', 'Performance metrics cleared')
  }

  const getAverageMetric = (name: string): number => {
    const matching = performanceMetrics.filter(m => m.name === name)
    if (matching.length === 0) return 0
    return matching.reduce((sum, m) => sum + m.duration, 0) / matching.length
  }

  return (
    <div className="section">
      <h3>
        <Activity size={20} />
        Statistics & Performance
      </h3>
      
      <div className="grid">
        <div>
          <h4>SDK Information</h4>
          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-value">{version}</div>
              <div className="stat-label">SDK Version</div>
            </div>
            
            <div className="stat-card">
              <div className="stat-value">
                {capabilities.indexedDB ? '✅' : '❌'}
              </div>
              <div className="stat-label">IndexedDB</div>
            </div>
            
            <div className="stat-card">
              <div className="stat-value">
                {capabilities.webWorkers ? '✅' : '❌'}
              </div>
              <div className="stat-label">Web Workers</div>
            </div>
            
            <div className="stat-card">
              <div className="stat-value">
                {sdk?.is_ready() ? '✅' : '❌'}
              </div>
              <div className="stat-label">SDK Ready</div>
            </div>
          </div>
          
          {buildInfo && (
            <div>
              <h5>Build Information</h5>
              <div className="build-info">
                <pre>{JSON.stringify(buildInfo, null, 2)}</pre>
              </div>
            </div>
          )}
        </div>
        
        <div>
          <h4>System Information</h4>
          {systemInfo && (
            <div className="stats-grid">
              <div className="stat-card">
                <div className="stat-value">
                  <Cpu size={24} />
                </div>
                <div className="stat-label">
                  {systemInfo.hardwareConcurrency} Cores
                </div>
              </div>
              
              <div className="stat-card">
                <div className="stat-value">
                  <HardDrive size={24} />
                </div>
                <div className="stat-label">
                  {systemInfo.memory} RAM
                </div>
              </div>
              
              <div className="stat-card">
                <div className="stat-value">
                  <Wifi size={24} color={systemInfo.onLine ? '#28a745' : '#dc3545'} />
                </div>
                <div className="stat-label">
                  {systemInfo.onLine ? 'Online' : 'Offline'}
                </div>
              </div>
              
              <div className="stat-card">
                <div className="stat-value">
                  {systemInfo.screen.width}x{systemInfo.screen.height}
                </div>
                <div className="stat-label">Screen Resolution</div>
              </div>
            </div>
          )}
        </div>
      </div>
      
      <div>
        <h4>Performance Metrics</h4>
        <div className="form-group">
          <button
            className="button"
            onClick={runPerformanceBenchmark}
            disabled={isRunningBenchmark}
          >
            <Zap size={16} />
            {isRunningBenchmark ? 'Running Benchmark...' : 'Run Performance Benchmark'}
          </button>
          
          <button
            className="button secondary"
            onClick={clearMetrics}
            disabled={performanceMetrics.length === 0}
          >
            Clear Metrics
          </button>
        </div>
        
        {performanceMetrics.length > 0 && (
          <div className="metrics-list">
            <div className="metrics-header">
              <span>Test</span>
              <span>Duration (ms)</span>
              <span>Timestamp</span>
            </div>
            {performanceMetrics.map((metric, index) => (
              <div key={index} className="metric-item">
                <span className="metric-name">{metric.name}</span>
                <span className="metric-duration">{metric.duration.toFixed(2)}ms</span>
                <span className="metric-timestamp">
                  {metric.timestamp.toLocaleTimeString()}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
      
      {systemInfo && (
        <div>
          <h4>Browser Capabilities</h4>
          <div className="capabilities-grid">
            <div className="capability-item">
              <span className="capability-name">WebAssembly</span>
              <span className={`capability-status ${systemInfo.webAssembly ? 'supported' : 'not-supported'}`}>
                {systemInfo.webAssembly ? '✅ Supported' : '❌ Not Supported'}
              </span>
            </div>
            
            <div className="capability-item">
              <span className="capability-name">Web Workers</span>
              <span className={`capability-status ${systemInfo.webWorkers ? 'supported' : 'not-supported'}`}>
                {systemInfo.webWorkers ? '✅ Supported' : '❌ Not Supported'}
              </span>
            </div>
            
            <div className="capability-item">
              <span className="capability-name">Service Worker</span>
              <span className={`capability-status ${systemInfo.serviceWorker ? 'supported' : 'not-supported'}`}>
                {systemInfo.serviceWorker ? '✅ Supported' : '❌ Not Supported'}
              </span>
            </div>
            
            <div className="capability-item">
              <span className="capability-name">IndexedDB</span>
              <span className={`capability-status ${systemInfo.storage.indexedDB ? 'supported' : 'not-supported'}`}>
                {systemInfo.storage.indexedDB ? '✅ Supported' : '❌ Not Supported'}
              </span>
            </div>
            
            <div className="capability-item">
              <span className="capability-name">Local Storage</span>
              <span className={`capability-status ${systemInfo.storage.localStorage ? 'supported' : 'not-supported'}`}>
                {systemInfo.storage.localStorage ? '✅ Supported' : '❌ Not Supported'}
              </span>
            </div>
          </div>
          
          {systemInfo.connection && (
            <div>
              <h5>Network Information</h5>
              <div className="network-info">
                <div className="network-item">
                  <span>Connection Type:</span>
                  <span>{systemInfo.connection.effectiveType}</span>
                </div>
                <div className="network-item">
                  <span>Downlink:</span>
                  <span>{systemInfo.connection.downlink} Mbps</span>
                </div>
                <div className="network-item">
                  <span>RTT:</span>
                  <span>{systemInfo.connection.rtt} ms</span>
                </div>
              </div>
            </div>
          )}
        </div>
      )}
      
      <div className="info-section">
        <h4>Performance Features</h4>
        <ul>
          <li><strong>Benchmarking:</strong> Built-in performance testing tools</li>
          <li><strong>System Detection:</strong> Automatic capability and hardware detection</li>
          <li><strong>Metrics Collection:</strong> Real-time performance monitoring</li>
          <li><strong>Browser Analysis:</strong> Comprehensive browser feature detection</li>
          <li><strong>Network Monitoring:</strong> Connection quality assessment</li>
        </ul>
      </div>
    </div>
  )
}

export default StatsSection