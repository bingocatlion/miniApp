import React, { useState, useEffect } from 'react'
import { Wifi, WifiOff, Upload, Download, MessageCircle, Database, Settings, Activity } from 'lucide-react'
import { MpSdkProvider, useSDK } from './hooks/useSDK'
import AuthSection from './components/AuthSection'
import FileSection from './components/FileSection'
import MessagingSection from './components/MessagingSection'
import StorageSection from './components/StorageSection'
import LogSection from './components/LogSection'
import StatsSection from './components/StatsSection'
import './App.css'

const AppContent: React.FC = () => {
  const { sdk, isInitialized, isInitializing, error, logs } = useSDK()
  const [activeTab, setActiveTab] = useState<string>('auth')

  const tabs = [
    { id: 'auth', label: 'Authentication', icon: Settings },
    { id: 'files', label: 'File Management', icon: Upload },
    { id: 'messaging', label: 'Messaging', icon: MessageCircle },
    { id: 'storage', label: 'Storage', icon: Database },
    { id: 'stats', label: 'Statistics', icon: Activity },
  ]

  const renderTabContent = () => {
    if (!isInitialized) {
      return (
        <div className="section">
          <div className="loading-state">
            {isInitializing ? (
              <div>
                <div className="spinner"></div>
                <p>Initializing Owl SDK...</p>
              </div>
            ) : error ? (
              <div className="error-state">
                <h3>Initialization Error</h3>
                <p>{error}</p>
                <button className="button" onClick={() => window.location.reload()}>
                  Retry
                </button>
              </div>
            ) : (
              <div>
                <h3>SDK Not Initialized</h3>
                <p>The SDK is not yet initialized. Please wait...</p>
              </div>
            )}
          </div>
        </div>
      )
    }

    switch (activeTab) {
      case 'auth':
        return <AuthSection />
      case 'files':
        return <FileSection />
      case 'messaging':
        return <MessagingSection />
      case 'storage':
        return <StorageSection />
      case 'stats':
        return <StatsSection />
      default:
        return <AuthSection />
    }
  }

  return (
    <div className="sdk-container">
      <header className="app-header">
        <h1>🚀 Owl SDK React TypeScript Example</h1>
        <p>
          Comprehensive demonstration of the Owl SDK WebAssembly bindings in a React TypeScript application.
          This example showcases authentication, file management, real-time messaging, and persistent storage capabilities.
        </p>
        
        <div className="sdk-status">
          <div className="status-item">
            <span className="status-label">SDK Status:</span>
            <span className={`status-badge ${isInitialized ? 'status-connected' : 'status-disconnected'}`}>
              {isInitialized ? 'Ready' : isInitializing ? 'Initializing' : 'Not Ready'}
            </span>
          </div>
          <div className="status-item">
            <span className="status-label">WASM:</span>
            <span className="status-badge status-connected">Loaded</span>
          </div>
          <div className="status-item">
            <span className="status-label">IndexedDB:</span>
            <span className="status-badge status-connected">
              {typeof indexedDB !== 'undefined' ? 'Supported' : 'Not Supported'}
            </span>
          </div>
        </div>
      </header>

      <nav className="tab-navigation">
        {tabs.map((tab) => {
          const Icon = tab.icon
          return (
            <button
              key={tab.id}
              className={`tab-button ${activeTab === tab.id ? 'active' : ''}`}
              onClick={() => setActiveTab(tab.id)}
              disabled={!isInitialized}
            >
              <Icon size={16} />
              {tab.label}
            </button>
          )
        })}
      </nav>

      <main className="main-content">
        {renderTabContent()}
      </main>

      <LogSection logs={logs} />
    </div>
  )
}

const App: React.FC = () => {
  return (
    <MpSdkProvider>
      <AppContent />
    </MpSdkProvider>
  )
}

export default App