# Owl SDK WASM Examples

This directory contains comprehensive example applications demonstrating all features of the Owl SDK WebAssembly bindings across different platforms and frameworks.

## 📁 Available Examples

### 1. Vanilla JavaScript Web Example (`web-example.html`)
- **Platform**: Browser (vanilla JavaScript)
- **Features**: Complete SDK demonstration with interactive UI
- **Highlights**:
  - Authentication management
  - File upload/download with progress tracking
  - Real-time messaging
  - IndexedDB storage operations
  - Performance monitoring
  - Interactive logging

**Usage**: Open `web-example.html` in a modern browser

### 2. TypeScript Example (`typescript-example.ts`)
- **Platform**: Node.js/Browser (TypeScript)
- **Features**: Programmatic SDK usage with full type safety
- **Highlights**:
  - Complete TypeScript integration
  - Error handling patterns
  - Performance measurement
  - Async/await usage
  - Cross-platform compatibility

**Usage**: 
```bash
npx tsx typescript-example.ts  # Node.js
# Or include in browser with module bundler
```

### 3. TypeScript Browser Example (`typescript-browser-example.html`)
- **Platform**: Browser (TypeScript + HTML)
- **Features**: Interactive browser demo with TypeScript
- **Highlights**:
  - Modern ES modules
  - TypeScript type checking
  - Interactive UI components
  - Real-time updates
  - Responsive design

**Usage**: Serve with a local HTTP server and open in browser

### 4. Node.js Example (`nodejs-example.js`)
- **Platform**: Node.js (CommonJS)
- **Features**: Server-side SDK usage demonstration
- **Highlights**:
  - File system operations
  - Command-line interface
  - Performance benchmarking
  - Error handling
  - Logging and monitoring

**Usage**: 
```bash
node nodejs-example.js
```

### 5. React TypeScript Example (`react-typescript-example/`)
- **Platform**: Browser (React + TypeScript + Vite)
- **Features**: Production-ready React application
- **Highlights**:
  - Modern React hooks and context
  - Component-based architecture
  - Real-time state management
  - Responsive design
  - Comprehensive UI/UX

**Usage**:
```bash
cd react-typescript-example
npm install
npm run dev
```

### 6. Animation Emoji Demo (`animation-emoji-demo.html`)
- **Platform**: Browser (vanilla JavaScript + SDK WASM)
- **Features**: TGS/Lottie player lifecycle and WebM custom emoji playback
- **Highlights**:
  - Uses `WasmAnimationManager` to load bundled `.tgs` assets
  - Exercises play, pause, stop, seek, visible-only ticking, and cache stats
  - Renders SDK frame buffers to `<canvas>`
  - Plays `WEBM_AgADLT8AAgiT0Uk.webm` through native browser media

**Usage**:
```bash
cd /Volumes/KIOXIA/Mp/sdk-workspace/bindings-wasm
python3 -m http.server 8080
# Open http://localhost:8080/examples/animation-emoji-demo.html
```

The demo fetches fixture assets from `../../../demos` relative to the examples
directory, so serve it from `sdk-workspace/bindings-wasm` or another root that
keeps the repository layout available.

## 🚀 Quick Start

### Prerequisites
- Node.js 16+
- Modern browser with WebAssembly support
- HTTP server for browser examples

### Running Examples

1. **Browser Examples** (web-example.html, typescript-browser-example.html):
```bash
# Start a local HTTP server
npx serve .
# Or use Python
python -m http.server 8000
# Then open http://localhost:8000/web-example.html
```

2. **Node.js Examples**:
```bash
node nodejs-example.js
```

3. **TypeScript Examples**:
```bash
npx tsx typescript-example.ts
```

4. **React Example**:
```bash
cd react-typescript-example
npm install
npm run dev
```

## 🔧 Features Demonstrated

### Authentication
- Username/password login
- Token management and refresh
- Session persistence
- Authentication status checking

### File Management
- Large file upload with chunking
- Download with progress tracking
- Resumable transfers
- File caching and cache management
- Drag & drop support (browser examples)

### Real-time Messaging
- WebSocket connectivity
- Message sending and receiving
- Connection state management
- Message history retrieval
- Event-driven updates

### Storage & Caching
- IndexedDB integration
- TTL-based caching
- Batch operations
- Storage statistics
- Custom configuration

### Performance & Monitoring
- System capability detection
- Performance benchmarking
- Memory usage monitoring
- Network information
- Real-time logging

## 📊 Testing & Validation

### Automated Validation
Run the validation script to check all examples:
```bash
node validate-examples.js
```

This script validates:
- File structure completeness
- Package configuration
- Component integrity
- Cross-platform compatibility

### Optional Real ffmpeg.wasm Validation

The default validation uses a mock ffmpeg adapter so offline SDK checks do not
download or bundle ffmpeg.wasm. To verify the same adapter against the real
`@ffmpeg/ffmpeg` runtime, install the optional packages in this examples
workspace and opt in with an environment variable:

```bash
npm install --no-save @ffmpeg/ffmpeg @ffmpeg/util
MP_RUN_REAL_FFMPEG_WASM=1 node validate-real-ffmpeg-wasm.js
```

The validator runs `createFfmpegWasmVideoEditor(...)` through a real
`export_mp4` task, checks `+faststart` args, and confirms exported bytes are
written to the media output store. Set `MP_REAL_FFMPEG_INPUT` to override
the default demo video path.

### Manual Testing Checklist

#### Browser Examples
- [ ] SDK initializes without errors
- [ ] `animation-emoji-demo.html` imports `WasmAnimationManager`
- [ ] TGS asset loads, play/pause/visibility controls update state
- [ ] Canvas frame changes while the player is visible and playing
- [ ] WebM custom emoji starts or reports a browser codec error
- [ ] Authentication flow works
- [ ] File upload/download functions
- [ ] Messaging connects and sends messages
- [ ] Storage operations complete successfully
- [ ] UI is responsive and interactive
- [ ] Logs display correctly

#### Node.js Examples
- [ ] Script runs without errors
- [ ] All SDK features execute
- [ ] Performance benchmarks complete
- [ ] Error handling works correctly
- [ ] Output is properly formatted

#### React Example
- [ ] Application builds successfully
- [ ] All components render correctly
- [ ] State management works
- [ ] Real-time updates function
- [ ] TypeScript compilation passes
- [ ] Responsive design works

## 🌐 Browser Compatibility

All examples support:
- Chrome 57+ (WebAssembly support)
- Firefox 52+ (WebAssembly support)
- Safari 11+ (WebAssembly support)
- Edge 16+ (WebAssembly support)

## 📝 Development Notes

### Code Organization
- Each example is self-contained
- Shared utilities are documented
- TypeScript definitions are comprehensive
- Error handling is consistent

### Best Practices Demonstrated
- Proper async/await usage
- Memory management
- Error boundary patterns
- Performance optimization
- Accessibility considerations

### Common Patterns
- SDK initialization and lifecycle
- Progress callback implementation
- Event listener management
- State synchronization
- Error propagation

## 🔍 Troubleshooting

### Common Issues

1. **WASM Loading Errors**
   - Ensure WASM files are served with correct MIME type
   - Check CORS headers for cross-origin requests
   - Verify file paths are correct

2. **IndexedDB Errors**
   - Check browser storage quotas
   - Verify IndexedDB support
   - Clear browser data if corrupted

3. **WebSocket Connection Issues**
   - Verify API endpoint configuration
   - Check network connectivity
   - Review CORS policies

4. **Build/Compilation Errors**
   - Ensure all dependencies are installed
   - Check TypeScript configuration
   - Verify import paths

### Debug Mode
Enable debug logging in browser console or Node.js output to troubleshoot issues.

## 📚 Additional Resources

- [Owl SDK Documentation](../README.md)
- [TypeScript Definitions](../types/index.d.ts)
- [API Reference](../docs/)
- [Performance Guide](../docs/performance.md)

## 🤝 Contributing

To add new examples or improve existing ones:

1. Follow the established patterns
2. Include comprehensive documentation
3. Add validation to the test script
4. Test across multiple browsers/environments
5. Update this README

## 📄 License

These examples are part of the Owl SDK and are licensed under the MIT License.
