# Integration Tests for WASM Bindings

This directory contains integration tests for the WASM bindings in browser environments.

## Purpose

Integration tests verify end-to-end workflows and cross-platform behavior:
- Complete authentication → file upload → messaging workflows
- Progress callbacks in browser environment
- Error handling across the stack
- Browser compatibility (Chrome, Firefox, Safari, Edge)

**Requirements Validated**: 17.3, 1.7, 3.8, 4.8, 14.1, 14.4

## Testing Framework

We use **wasm-bindgen-test** for browser-based Rust tests and **fast-check** for JavaScript property-based tests.

## Test Files

### Rust Tests (wasm-bindgen-test)

- **`e2e_workflow_test.rs`** - End-to-end workflow tests
  - Complete authentication → file upload workflow
  - Progress callback completeness and monotonicity
  - Concurrent operations with independent progress
  - Error handling and propagation
  - Large file and zero-size file handling
  
- **`browser_compatibility_test.rs`** - Cross-browser compatibility tests
  - TypedArray compatibility
  - Promise and async/await compatibility
  - String encoding compatibility
  - Hash function compatibility
  - Email validation and utility functions
  - Memory management and large data transfers
  - Concurrent operations

### JavaScript Tests

- **`wasm_integration_test.js`** - JavaScript integration tests
  - Complete workflow tests (auth → upload → messaging)
  - Progress callback behavior in browser environment
  - Error handling across the stack
  - Connection state management
  - Property-based tests using fast-check
  - Browser compatibility tests

- **`test-runner.js`** - Test runner for Node.js environment

## Running Tests

### Run Rust Tests in Browser

```bash
# Navigate to bindings-wasm directory
cd sdk-workspace/bindings-wasm

# Run in headless Chrome
wasm-pack test --headless --chrome

# Run in headless Firefox
wasm-pack test --headless --firefox

# Run in headless Safari (macOS only)
wasm-pack test --headless --safari

# Run with console output
wasm-pack test --headless --chrome -- --nocapture

# Run specific test file
wasm-pack test --headless --chrome --test e2e_workflow_test
wasm-pack test --headless --chrome --test browser_compatibility_test
```

### Run JavaScript Tests

```bash
# Navigate to integration tests directory
cd sdk-workspace/bindings-wasm/tests/integration

# Install dependencies (first time only)
npm install

# Run JavaScript tests
npm test

# Or run directly with Node.js
node --experimental-wasm-modules test-runner.js
```

### Run All Tests

```bash
# From bindings-wasm directory
cd sdk-workspace/bindings-wasm

# Run Rust tests
wasm-pack test --headless --chrome
wasm-pack test --headless --firefox

# Run JavaScript tests
cd tests/integration
npm test
```

## Test Coverage

### Workflows Tested

1. **Authentication Workflow**
   - SDK initialization
   - User authentication
   - Token management
   - Auth state verification

2. **File Upload Workflow**
   - File upload with progress tracking
   - Progress callback invocation
   - Upload completion verification
   - Error handling

3. **File Download Workflow**
   - File download with progress tracking
   - Progress callback during download
   - Download completion verification

4. **Messaging Workflow**
   - Client initialization
   - Connection establishment
   - Authentication
   - Message sending and receiving
   - Connection state changes

### Properties Tested

- **Property 1**: Progress callback completeness (start, middle, end)
- **Property 2**: Progress callback monotonicity
- **Property 4**: Error message preservation
- **Property 23**: Async methods return Promises

### Browser Features Tested

- TypedArray support (Uint8Array, etc.)
- Promise and async/await
- String encoding (UTF-8, Base64)
- Cryptographic functions (SHA256)
- Memory management
- Large data transfers
- Concurrent operations

## Requirements

### Software Requirements

- **Rust** (latest stable)
- **wasm-pack**: `cargo install wasm-pack`
- **Node.js** (v18.0.0 or higher)
- **npm** (comes with Node.js)

### Browser Requirements

For automated testing:
- Chrome/Chromium (for --chrome flag)
- Firefox (for --firefox flag)
- Safari (for --safari flag, macOS only)

Browser drivers are automatically managed by wasm-pack.

## Troubleshooting

### Tests fail with "WebDriver not found"

Install the appropriate browser driver:
- Chrome: ChromeDriver
- Firefox: GeckoDriver
- Safari: Enable "Allow Remote Automation" in Safari's Develop menu

### Tests timeout in headless mode

Increase timeout or run in non-headless mode:
```bash
wasm-pack test --chrome  # Non-headless mode
```

### JavaScript tests fail with module errors

Ensure you're using Node.js v18+ with ES modules support:
```bash
node --version  # Should be v18.0.0 or higher
```

### WASM compilation errors

Rebuild the WASM module:
```bash
cd sdk-workspace/bindings-wasm
wasm-pack build --target web
```

## Continuous Integration

These tests are designed to run in CI environments:

```yaml
# Example GitHub Actions workflow
- name: Run WASM tests
  run: |
    cd sdk-workspace/bindings-wasm
    wasm-pack test --headless --chrome
    wasm-pack test --headless --firefox
    cd tests/integration
    npm install
    npm test
```

## Test Output

Successful test output should look like:
```
running 12 tests
test e2e_workflow_test::test_complete_auth_and_upload_workflow ... ok
test e2e_workflow_test::test_progress_callback_completeness ... ok
test e2e_workflow_test::test_progress_callback_monotonicity ... ok
test browser_compatibility_test::test_typed_array_compatibility ... ok
...
test result: ok. 12 passed; 0 failed; 0 ignored
```

## Contributing

When adding new integration tests:

1. Add test to appropriate file (e2e_workflow_test.rs or browser_compatibility_test.rs)
2. Document which requirements the test validates
3. Use descriptive test names
4. Add console logging for debugging
5. Update this README with new test descriptions
