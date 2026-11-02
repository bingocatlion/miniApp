# Owl SDK React TypeScript Example

A comprehensive React TypeScript application demonstrating all features of the Owl SDK WebAssembly bindings.

## Features

This example application showcases:

- **🔐 Authentication Management**: Login, logout, token refresh, and session persistence
- **📁 File Management**: Upload, download, progress tracking, and caching
- **💬 Real-time Messaging**: WebSocket connectivity, message history, and event handling
- **💾 Storage Operations**: IndexedDB integration, caching with TTL, and batch operations
- **📊 Performance Monitoring**: System information, benchmarking, and capability detection
- **📝 Activity Logging**: Real-time logging with filtering and export functionality

## Getting Started

### Prerequisites

- Node.js 16+ 
- npm or yarn
- Modern browser with WebAssembly support

### Installation

1. Navigate to the example directory:
```bash
cd sdk-workspace/bindings-wasm/examples/react-typescript-example
```

2. Install dependencies:
```bash
npm install
```

3. Start the development server:
```bash
npm run dev
```

4. Open your browser to `http://localhost:3000`

### Building for Production

```bash
npm run build
npm run preview
```

## Project Structure

```
src/
├── components/           # React components for each SDK feature
│   ├── AuthSection.tsx      # Authentication management
│   ├── FileSection.tsx      # File upload/download
│   ├── MessagingSection.tsx # Real-time messaging
│   ├── StorageSection.tsx   # Storage and caching
│   ├── StatsSection.tsx     # Performance and system info
│   └── LogSection.tsx       # Activity logging
├── hooks/
│   └── useSDK.tsx          # SDK context and state management
├── App.tsx                 # Main application component
├── App.css                 # Application-specific styles
├── index.css               # Global styles
└── main.tsx                # Application entry point
```

## Key Components

### SDK Context (`useSDK`)

The `useSDK` hook provides:
- SDK initialization and lifecycle management
- Component instances (auth, file, messaging, storage)
- Logging system with different levels
- Error handling and status tracking
- Version and capability information

### Authentication Section

Demonstrates:
- Username/password login
- Token management and refresh
- Authentication status checking
- Secure token storage

### File Management Section

Features:
- Drag & drop file selection
- Large file upload with chunking
- Progress tracking for uploads/downloads
- File caching and cache management
- Resumable transfers

### Messaging Section

Includes:
- WebSocket connection management
- Real-time message sending/receiving
- Connection state monitoring
- Message history retrieval
- Event-driven updates

### Storage Section

Showcases:
- IndexedDB operations (store, retrieve, delete)
- TTL-based caching
- Batch operations for efficiency
- Storage statistics and monitoring
- Custom store configuration

### Statistics Section

Provides:
- SDK version and build information
- System capability detection
- Performance benchmarking
- Browser feature analysis
- Network information (when available)

## Usage Examples

### Basic SDK Initialization

```typescript
import { MpSdkProvider, useSDK } from './hooks/useSDK'

function App() {
  return (
    <MpSdkProvider>
      <MyComponent />
    </MpSdkProvider>
  )
}

function MyComponent() {
  const { sdk, isInitialized, authManager } = useSDK()
  
  if (!isInitialized) {
    return <div>Loading SDK...</div>
  }
  
  // Use SDK components...
}
```

### File Upload with Progress

```typescript
const { fileManager, addLog } = useSDK()

const uploadFile = async (file: File) => {
  const fileData = new Uint8Array(await file.arrayBuffer())
  
  const fileId = await fileManager.upload_large_file(
    fileData,
    file.name,
    (current, total) => {
      const progress = (current / total) * 100
      console.log(`Upload progress: ${progress}%`)
    }
  )
  
  addLog('success', `File uploaded: ${fileId}`)
}
```

### Real-time Messaging

```typescript
const { messagingClient, addLog } = useSDK()

useEffect(() => {
  messagingClient.set_message_listener((message) => {
    addLog('info', `New message: ${message.content}`)
  })
  
  messagingClient.set_connection_state_listener((state) => {
    addLog('info', `Connection: ${state}`)
  })
}, [messagingClient])
```

## Configuration

The SDK is configured in `src/hooks/useSDK.tsx`:

```typescript
const config: SdkConfig = {
  api_endpoint: 'https://api.example.com',
  storage_path: 'mp_example', // IndexedDB name prefix (browser form of the storage dir)
  cache_size_limit: 100 * 1024 * 1024, // 100MB
  chunk_size: 1024 * 1024, // 1MB chunks
  enable_auto_retry: true,
}
```

## Styling

The application uses:
- CSS Grid and Flexbox for responsive layouts
- CSS custom properties for theming
- Dark/light mode support via `prefers-color-scheme`
- Lucide React icons for consistent iconography

## Browser Compatibility

- Chrome 57+ (WebAssembly support)
- Firefox 52+ (WebAssembly support)
- Safari 11+ (WebAssembly support)
- Edge 16+ (WebAssembly support)

## Development

### Available Scripts

- `npm run dev` - Start development server
- `npm run build` - Build for production
- `npm run preview` - Preview production build
- `npm run lint` - Run ESLint
- `npm run type-check` - Run TypeScript type checking

### Code Quality

The project includes:
- TypeScript for type safety
- ESLint for code quality
- Prettier for code formatting (via editor integration)
- Strict TypeScript configuration

## Troubleshooting

### Common Issues

1. **WASM Loading Errors**: Ensure your server serves WASM files with correct MIME type
2. **CORS Issues**: The development server includes CORS headers for WASM
3. **IndexedDB Errors**: Check browser compatibility and storage quotas
4. **WebSocket Connection**: Verify API endpoint configuration

### Debug Mode

Enable debug logging by checking the browser console and the in-app log section.

## Contributing

1. Fork the repository
2. Create a feature branch
3. Make your changes
4. Test thoroughly
5. Submit a pull request

## License

This example is part of the Owl SDK and is licensed under the MIT License.