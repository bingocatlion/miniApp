# Unit Tests for WASM Bindings

This directory contains unit tests for the WASM bindings layer.

## Purpose

Unit tests verify specific examples, edge cases, and error conditions for individual components:
- Authentication manager bindings
- File client bindings
- Messaging client bindings
- Error handling and conversion
- Callback mechanisms

## Running Tests

```bash
# Run all unit tests
cargo test --package mp-sdk-wasm --test unit

# Run specific test file
cargo test --package mp-sdk-wasm --test unit::auth_tests
```

## Test Organization

- `auth_tests.rs` - Authentication manager unit tests
- `file_tests.rs` - File client unit tests
- `messaging_tests.rs` - Messaging client unit tests
- `error_tests.rs` - Error handling unit tests
- `callback_tests.rs` - Callback mechanism unit tests
