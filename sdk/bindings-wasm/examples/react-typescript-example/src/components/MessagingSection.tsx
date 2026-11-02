import React, { useState, useEffect } from 'react'
import { MessageCircle, Send, Wifi, WifiOff, Users, Clock } from 'lucide-react'
import { useSDK } from '../hooks/useSDK'
import { Message, ConnectionState } from '@mp/sdk-wasm'

const MessagingSection: React.FC = () => {
  const { messagingClient, addLog } = useSDK()
  const [connectionState, setConnectionState] = useState<ConnectionState>('Disconnected')
  const [messages, setMessages] = useState<Message[]>([])
  const [messageContent, setMessageContent] = useState('')
  const [recipient, setRecipient] = useState('demo-recipient')
  const [isConnecting, setIsConnecting] = useState(false)

  useEffect(() => {
    if (!messagingClient) return

    // Set up message listener
    messagingClient.set_message_listener((message: Message) => {
      setMessages(prev => [...prev, message])
      addLog('info', `New message from ${message.sender}: ${message.content}`)
    })

    // Set up connection state listener
    messagingClient.set_connection_state_listener((state: ConnectionState) => {
      setConnectionState(state)
      addLog('info', `Connection state changed to: ${state}`)
    })

    return () => {
      // Clean up listeners
      messagingClient.set_message_listener(undefined)
      messagingClient.set_connection_state_listener(undefined)
    }
  }, [messagingClient, addLog])

  const handleConnect = async () => {
    if (!messagingClient) return

    setIsConnecting(true)
    try {
      addLog('info', 'Connecting to messaging service...')
      await messagingClient.connect()
      addLog('success', 'Connected to messaging service')
    } catch (error) {
      addLog('error', `Connection failed: ${error}`)
    } finally {
      setIsConnecting(false)
    }
  }

  const handleDisconnect = async () => {
    if (!messagingClient) return

    try {
      addLog('info', 'Disconnecting from messaging service...')
      await messagingClient.disconnect()
      addLog('success', 'Disconnected from messaging service')
    } catch (error) {
      addLog('error', `Disconnection failed: ${error}`)
    }
  }

  const handleSendMessage = async () => {
    if (!messagingClient || !messageContent.trim() || !recipient.trim()) return

    try {
      addLog('info', `Sending message to ${recipient}: ${messageContent}`)
      await messagingClient.send_message(messageContent, recipient)
      
      // Add sent message to local list
      const sentMessage: Message = {
        id: `sent-${Date.now()}`,
        content: messageContent,
        sender: 'You',
        recipient: recipient,
        timestamp: Date.now(),
      }
      setMessages(prev => [...prev, sentMessage])
      
      setMessageContent('')
      addLog('success', 'Message sent successfully')
    } catch (error) {
      addLog('error', `Failed to send message: ${error}`)
    }
  }

  const handleGetHistory = async () => {
    if (!messagingClient || !recipient.trim()) return

    try {
      const peerUserId = recipient.trim()
      addLog('info', `Fetching private message history for ${peerUserId}...`)
      const history = await messagingClient.get_message_history(20, peerUserId)
      setMessages(history)
      addLog('success', `Retrieved ${history.length} scoped messages from history`)
    } catch (error) {
      addLog('error', `Failed to get message history: ${error}`)
    }
  }

  const handleKeyPress = (event: React.KeyboardEvent) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      handleSendMessage()
    }
  }

  const getConnectionIcon = () => {
    switch (connectionState) {
      case 'Connected':
        return <Wifi size={16} color="#28a745" />
      case 'Connecting':
      case 'Reconnecting':
        return <WifiOff size={16} color="#ffc107" />
      default:
        return <WifiOff size={16} color="#dc3545" />
    }
  }

  const getConnectionColor = () => {
    switch (connectionState) {
      case 'Connected':
        return 'status-connected'
      case 'Connecting':
      case 'Reconnecting':
        return 'status-connecting'
      default:
        return 'status-disconnected'
    }
  }

  return (
    <div className="section">
      <h3>
        <MessageCircle size={20} />
        Real-time Messaging
      </h3>
      
      <div className="grid">
        <div>
          <h4>Connection Management</h4>
          
          <div className="stats-grid">
            <div className="stat-card">
              <div className="stat-value">
                {getConnectionIcon()}
              </div>
              <div className="stat-label">
                <span className={`status-badge ${getConnectionColor()}`}>
                  {connectionState}
                </span>
              </div>
            </div>
            
            <div className="stat-card">
              <div className="stat-value">{messages.length}</div>
              <div className="stat-label">Messages</div>
            </div>
          </div>
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleConnect}
              disabled={isConnecting || connectionState === 'Connected'}
            >
              <Wifi size={16} />
              {isConnecting ? 'Connecting...' : 'Connect'}
            </button>
            
            <button
              className="button secondary"
              onClick={handleDisconnect}
              disabled={connectionState === 'Disconnected'}
            >
              <WifiOff size={16} />
              Disconnect
            </button>
            
            <button
              className="button secondary"
              onClick={handleGetHistory}
              disabled={connectionState !== 'Connected' || !recipient.trim()}
            >
              <Clock size={16} />
              Get User History
            </button>
          </div>
        </div>
        
        <div>
          <h4>Send Message</h4>
          
          <div className="form-group">
            <label htmlFor="recipient">
              <Users size={16} />
              Recipient
            </label>
            <input
              id="recipient"
              type="text"
              value={recipient}
              onChange={(e) => setRecipient(e.target.value)}
              placeholder="Enter recipient ID"
            />
          </div>
          
          <div className="form-group">
            <label htmlFor="message">Message Content</label>
            <textarea
              id="message"
              value={messageContent}
              onChange={(e) => setMessageContent(e.target.value)}
              onKeyPress={handleKeyPress}
              placeholder="Type your message here... (Press Enter to send)"
              rows={3}
            />
          </div>
          
          <div className="form-group">
            <button
              className="button"
              onClick={handleSendMessage}
              disabled={!messageContent.trim() || !recipient.trim() || connectionState !== 'Connected'}
            >
              <Send size={16} />
              Send Message
            </button>
          </div>
        </div>
      </div>
      
      <div>
        <h4>Message History</h4>
        <div className="message-list">
          {messages.length === 0 ? (
            <div className="empty-state">
              <MessageCircle size={48} color="#666" />
              <p>No messages yet. Connect and start messaging!</p>
            </div>
          ) : (
            messages.map((message) => (
              <div key={message.id} className="message-item">
                <div className="message-header">
                  <span className="message-sender">
                    {message.sender === 'You' ? 'You' : message.sender}
                  </span>
                  <span className="message-time">
                    {new Date(message.timestamp).toLocaleTimeString()}
                  </span>
                </div>
                <div className="message-content">
                  {message.content}
                </div>
                {message.recipient && message.sender === 'You' && (
                  <div className="message-recipient">
                    To: {message.recipient}
                  </div>
                )}
              </div>
            ))
          )}
        </div>
        
        {messages.length > 0 && (
          <div className="form-group">
            <button
              className="button secondary"
              onClick={() => setMessages([])}
            >
              Clear Messages
            </button>
          </div>
        )}
      </div>
      
      <div className="info-section">
        <h4>Messaging Features</h4>
        <ul>
          <li><strong>Real-time Communication:</strong> WebSocket-based messaging</li>
          <li><strong>Connection Management:</strong> Automatic reconnection and state tracking</li>
          <li><strong>Message History:</strong> Retrieve and display conversation history</li>
          <li><strong>Event Callbacks:</strong> Real-time message and connection state updates</li>
          <li><strong>Keyboard Shortcuts:</strong> Press Enter to send messages quickly</li>
        </ul>
      </div>
    </div>
  )
}

export default MessagingSection
