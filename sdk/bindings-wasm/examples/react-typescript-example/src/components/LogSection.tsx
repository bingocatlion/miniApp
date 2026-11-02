import React, { useRef, useEffect } from 'react'
import { Terminal, Trash2, Download } from 'lucide-react'
import { LogEntry } from '../hooks/useSDK'

interface LogSectionProps {
  logs: LogEntry[]
}

const LogSection: React.FC<LogSectionProps> = ({ logs }) => {
  const logContainerRef = useRef<HTMLDivElement>(null)

  // Auto-scroll to bottom when new logs are added
  useEffect(() => {
    if (logContainerRef.current) {
      logContainerRef.current.scrollTop = logContainerRef.current.scrollHeight
    }
  }, [logs])

  const clearLogs = () => {
    // This would be handled by the parent component
    console.log('Clear logs requested')
  }

  const downloadLogs = () => {
    const logText = logs
      .map(log => `[${log.timestamp.toISOString()}] ${log.level.toUpperCase()}: ${log.message}`)
      .join('\n')
    
    const blob = new Blob([logText], { type: 'text/plain' })
    const url = URL.createObjectURL(blob)
    const a = document.createElement('a')
    a.href = url
    a.download = `mp-sdk-logs-${new Date().toISOString().split('T')[0]}.txt`
    document.body.appendChild(a)
    a.click()
    document.body.removeChild(a)
    URL.revokeObjectURL(url)
  }

  const getLogIcon = (level: LogEntry['level']) => {
    switch (level) {
      case 'success':
        return '✅'
      case 'error':
        return '❌'
      case 'warn':
        return '⚠️'
      default:
        return 'ℹ️'
    }
  }

  const getLogColor = (level: LogEntry['level']) => {
    switch (level) {
      case 'success':
        return '#28a745'
      case 'error':
        return '#dc3545'
      case 'warn':
        return '#ffc107'
      default:
        return '#17a2b8'
    }
  }

  return (
    <div className="section">
      <div className="log-header">
        <h3>
          <Terminal size={20} />
          Activity Logs ({logs.length})
        </h3>
        
        <div className="log-actions">
          <button
            className="button secondary small"
            onClick={downloadLogs}
            disabled={logs.length === 0}
            title="Download logs as text file"
          >
            <Download size={14} />
            Download
          </button>
          
          <button
            className="button secondary small"
            onClick={clearLogs}
            disabled={logs.length === 0}
            title="Clear all logs"
          >
            <Trash2 size={14} />
            Clear
          </button>
        </div>
      </div>
      
      <div className="log-container" ref={logContainerRef}>
        {logs.length === 0 ? (
          <div className="log-empty">
            <Terminal size={48} color="#666" />
            <p>No logs yet. SDK activity will appear here.</p>
          </div>
        ) : (
          logs.map((log, index) => (
            <div key={index} className="log-entry">
              <span className="log-timestamp">
                {log.timestamp.toLocaleTimeString()}
              </span>
              <span 
                className="log-level"
                style={{ color: getLogColor(log.level) }}
              >
                {getLogIcon(log.level)} {log.level.toUpperCase()}
              </span>
              <span className="log-message">{log.message}</span>
            </div>
          ))
        )}
      </div>
      
      <div className="log-stats">
        <div className="log-stat">
          <span className="log-stat-label">Total:</span>
          <span className="log-stat-value">{logs.length}</span>
        </div>
        <div className="log-stat">
          <span className="log-stat-label">Errors:</span>
          <span className="log-stat-value error">
            {logs.filter(log => log.level === 'error').length}
          </span>
        </div>
        <div className="log-stat">
          <span className="log-stat-label">Warnings:</span>
          <span className="log-stat-value warn">
            {logs.filter(log => log.level === 'warn').length}
          </span>
        </div>
        <div className="log-stat">
          <span className="log-stat-label">Success:</span>
          <span className="log-stat-value success">
            {logs.filter(log => log.level === 'success').length}
          </span>
        </div>
      </div>
    </div>
  )
}

export default LogSection