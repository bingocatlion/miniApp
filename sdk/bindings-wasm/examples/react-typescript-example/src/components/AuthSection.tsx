import React, { useState, useEffect } from 'react'
import { Lock, Unlock, RefreshCw, User, Key } from 'lucide-react'
import { useSDK } from '../hooks/useSDK'

const AuthSection: React.FC = () => {
  const { authManager, addLog } = useSDK()
  const [username, setUsername] = useState('demo-user')
  const [password, setPassword] = useState('demo-password')
  const [isAuthenticated, setIsAuthenticated] = useState(false)
  const [token, setToken] = useState<string | null>(null)
  const [isLoading, setIsLoading] = useState(false)

  // Check authentication status
  const checkAuthStatus = async () => {
    if (!authManager) return

    try {
      const authenticated = await authManager.is_authenticated()
      setIsAuthenticated(authenticated)
      
      if (authenticated) {
        const currentToken = await authManager.get_token()
        setToken(currentToken)
        addLog('info', `Authentication status: ${authenticated ? 'authenticated' : 'not authenticated'}`)
        if (currentToken) {
          addLog('info', `Token: ${currentToken.substring(0, 20)}...`)
        }
      }
    } catch (error) {
      addLog('error', `Failed to check auth status: ${error}`)
    }
  }

  useEffect(() => {
    checkAuthStatus()
  }, [authManager])

  const handleLogin = async () => {
    if (!authManager || !username || !password) return

    setIsLoading(true)
    try {
      addLog('info', `Attempting to login as ${username}...`)
      await authManager.login(username, password)
      addLog('success', 'Login successful!')
      await checkAuthStatus()
    } catch (error) {
      addLog('error', `Login failed: ${error}`)
    } finally {
      setIsLoading(false)
    }
  }

  const handleLogout = async () => {
    if (!authManager) return

    setIsLoading(true)
    try {
      addLog('info', 'Logging out...')
      await authManager.logout()
      addLog('success', 'Logout successful!')
      setIsAuthenticated(false)
      setToken(null)
    } catch (error) {
      addLog('error', `Logout failed: ${error}`)
    } finally {
      setIsLoading(false)
    }
  }

  const handleRefreshToken = async () => {
    if (!authManager) return

    setIsLoading(true)
    try {
      addLog('info', 'Refreshing authentication token...')
      await authManager.refresh_token()
      addLog('success', 'Token refreshed successfully!')
      await checkAuthStatus()
    } catch (error) {
      addLog('error', `Token refresh failed: ${error}`)
    } finally {
      setIsLoading(false)
    }
  }

  return (
    <div className="section">
      <h3>
        <Lock size={20} />
        Authentication Management
      </h3>
      
      <div className="grid">
        <div>
          <h4>Login Credentials</h4>
          <div className="form-group">
            <label htmlFor="username">
              <User size={16} />
              Username
            </label>
            <input
              id="username"
              type="text"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder="Enter username"
              disabled={isLoading}
            />
          </div>
          
          <div className="form-group">
            <label htmlFor="password">
              <Key size={16} />
              Password
            </label>
            <input
              id="password"
              type="password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="Enter password"
              disabled={isLoading}
            />
          </div>
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleLogin}
              disabled={isLoading || !username || !password || isAuthenticated}
            >
              {isLoading ? 'Logging in...' : 'Login'}
            </button>
            
            <button
              className="button secondary"
              onClick={handleLogout}
              disabled={isLoading || !isAuthenticated}
            >
              {isLoading ? 'Logging out...' : 'Logout'}
            </button>
            
            <button
              className="button secondary"
              onClick={handleRefreshToken}
              disabled={isLoading || !isAuthenticated}
            >
              <RefreshCw size={16} />
              Refresh Token
            </button>
          </div>
        </div>
        
        <div>
          <h4>Authentication Status</h4>
          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-value">
                {isAuthenticated ? (
                  <Unlock size={24} color="#28a745" />
                ) : (
                  <Lock size={24} color="#dc3545" />
                )}
              </div>
              <div className="stat-label">
                {isAuthenticated ? 'Authenticated' : 'Not Authenticated'}
              </div>
            </div>
            
            <div className="stat-card">
              <div className="stat-value">
                {token ? 'Yes' : 'No'}
              </div>
              <div className="stat-label">Token Available</div>
            </div>
          </div>
          
          {token && (
            <div className="form-group">
              <label>Authentication Token</label>
              <textarea
                value={token}
                readOnly
                rows={4}
                style={{ fontSize: '12px', fontFamily: 'monospace' }}
              />
            </div>
          )}
          
          <div className="form-group">
            <button
              className="button secondary"
              onClick={checkAuthStatus}
              disabled={isLoading}
            >
              Check Status
            </button>
          </div>
        </div>
      </div>
      
      <div className="info-section">
        <h4>Authentication Information</h4>
        <p>
          This section demonstrates the authentication capabilities of the Owl SDK. 
          Use the demo credentials or enter your own to test login functionality.
        </p>
        <ul>
          <li><strong>Login:</strong> Authenticate with username and password</li>
          <li><strong>Token Management:</strong> Automatic token handling and refresh</li>
          <li><strong>Session Persistence:</strong> Maintain authentication state</li>
          <li><strong>Secure Storage:</strong> Tokens are stored securely in IndexedDB</li>
        </ul>
      </div>
    </div>
  )
}

export default AuthSection