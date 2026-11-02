/**
 * Test Runner for WASM Integration Tests
 * 
 * This script runs the integration tests in a Node.js environment.
 * For browser testing, use: wasm-pack test --headless --chrome
 */

import { runAllTests } from './wasm_integration_test.js';

console.log('='.repeat(60));
console.log('WASM Integration Test Runner');
console.log('='.repeat(60));
console.log('');

runAllTests()
    .then(() => {
        console.log('');
        console.log('='.repeat(60));
        console.log('✓ All integration tests completed successfully');
        console.log('='.repeat(60));
        process.exit(0);
    })
    .catch((error) => {
        console.error('');
        console.error('='.repeat(60));
        console.error('✗ Integration tests failed');
        console.error('='.repeat(60));
        console.error(error);
        process.exit(1);
    });
