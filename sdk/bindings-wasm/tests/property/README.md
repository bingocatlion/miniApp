# Property-Based Tests for WASM Bindings

This directory contains property-based tests for the WASM bindings layer.

## Purpose

Property-based tests verify universal properties that should hold across all inputs:
- Progress callback monotonicity and completeness
- Error message preservation
- Cancellation behavior
- Thread safety properties

## Testing Framework

We use **proptest** for Rust-side property testing and **fast-check** for JavaScript-side testing.

## Running Tests

```bash
# Run all property tests
cargo test --package mp-sdk-wasm --test property

# Run specific property test
cargo test --package mp-sdk-wasm --test property::progress_callback_tests

# Run with more iterations (default is 100)
PROPTEST_CASES=1000 cargo test --package mp-sdk-wasm --test property
```

## Test Organization

- `progress_callback_tests.rs` - Progress callback properties (Property 1, 2)
- `error_handling_tests.rs` - Error handling properties (Property 4, 5)
- `cancellation_tests.rs` - Operation cancellation properties (Property 3)
- `async_tests.rs` - Async behavior properties (Property 23)

## Property Test Format

Each property test must include:
1. A comment referencing the design document property
2. Format: `// Feature: sdk-bindings-completion, Property {number}: {property_text}`
3. Minimum 100 iterations per test
