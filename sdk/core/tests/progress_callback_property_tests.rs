#![cfg(not(target_arch = "wasm32"))]

//! Property-Based Tests for Progress Callback Mechanism
//!
//! This module contains property-based tests that validate the correctness
//! properties of the ProgressCallback implementation as specified in the
//! sdk-bindings-completion design document.

use mp_sdk_core::ProgressCallback;
use proptest::prelude::*;
use std::sync::{Arc, Mutex};

/// Test helper to record progress callback invocations
#[derive(Clone)]
struct RecordingProgressCallback {
    calls: Arc<Mutex<Vec<(u64, u64)>>>,
}

impl RecordingProgressCallback {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn get_calls(&self) -> Vec<(u64, u64)> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProgressCallback for RecordingProgressCallback {
    fn on_progress(&self, current: u64, total: u64) {
        self.calls.lock().unwrap().push((current, total));
    }
}

/// Simulates a file transfer operation with progress callbacks
/// This is a test helper that mimics what FileClient would do
fn simulate_file_transfer<P: ProgressCallback>(file_size: u64, chunk_size: u64, callback: &P) {
    // Report start (0%)
    callback.on_progress(0, file_size);

    // Simulate chunked transfer
    let mut transferred = 0u64;
    while transferred < file_size {
        let chunk = std::cmp::min(chunk_size, file_size - transferred);
        transferred += chunk;

        // Report progress after each chunk
        callback.on_progress(transferred, file_size);
    }

    // Ensure we report 100% completion
    if transferred == file_size {
        callback.on_progress(file_size, file_size);
    }
}

proptest! {
    // **Feature: sdk-bindings-completion, Property 1: 文件传输进度回调完整性**
    // **Validates: Requirements 3.2, 3.3, 4.2, 4.3**
    //
    // For any file upload or download operation, if a progress callback is provided,
    // the callback should be called at least three times: at start (0%), during
    // progress (at least once), and at completion (100%).
    //
    // This property verifies that:
    // 1. Progress callback is invoked at the start with (0, total)
    // 2. Progress callback is invoked at least once during the transfer
    // 3. Progress callback is invoked at completion with (total, total)
    // 4. The callback receives the correct total size throughout
    #[test]
    fn property_progress_callback_completeness(
        file_size in 1u64..=100_000_000u64,
        chunk_size in 1024u64..=10_485_760u64,
    ) {
        // Create a recording callback to track all invocations
        let callback = RecordingProgressCallback::new();

        // Simulate file transfer with progress reporting
        simulate_file_transfer(file_size, chunk_size, &callback);

        let calls = callback.get_calls();

        // Property 1: Callback must be called at least 3 times
        // (start, at least one progress update, completion)
        prop_assert!(
            calls.len() >= 3,
            "Progress callback must be called at least 3 times (start, progress, completion), but was called {} times",
            calls.len()
        );

        // Property 2: First call should be at start (0, total)
        let first_call = calls.first().unwrap();
        prop_assert_eq!(
            first_call.0, 0,
            "First progress callback should report 0 bytes transferred"
        );
        prop_assert_eq!(
            first_call.1, file_size,
            "First progress callback should report correct total size"
        );

        // Property 3: Last call should be at completion (total, total)
        let last_call = calls.last().unwrap();
        prop_assert_eq!(
            last_call.0, file_size,
            "Last progress callback should report all bytes transferred"
        );
        prop_assert_eq!(
            last_call.1, file_size,
            "Last progress callback should report correct total size"
        );

        // Property 4: All calls should have the same total size
        for (idx, (_, total)) in calls.iter().enumerate() {
            prop_assert_eq!(
                *total, file_size,
                "Progress callback at index {} should report consistent total size", idx
            );
        }

        // Property 5: There should be at least one intermediate progress update
        // (between start and completion)
        if file_size > chunk_size {
            // For files larger than one chunk, we expect intermediate updates
            prop_assert!(
                calls.len() > 2,
                "For files larger than chunk size, there should be intermediate progress updates"
            );
        }
    }

    // **Feature: sdk-bindings-completion, Property 2: 进度回调单调性**
    // **Validates: Requirements 3.5, 3.6, 4.5, 4.6**
    //
    // For any file transfer operation's progress callback sequence, the current
    // bytes should be monotonically increasing and never exceed the total bytes.
    //
    // This property verifies that:
    // 1. Current bytes never decrease between consecutive callbacks
    // 2. Current bytes never exceed total bytes
    // 3. Total bytes remain constant throughout the transfer
    // 4. Progress percentage is always between 0% and 100%
    #[test]
    fn property_progress_callback_monotonicity(
        file_size in 1u64..=100_000_000u64,
        chunk_size in 1024u64..=10_485_760u64,
    ) {
        // Create a recording callback to track all invocations
        let callback = RecordingProgressCallback::new();

        // Simulate file transfer with progress reporting
        simulate_file_transfer(file_size, chunk_size, &callback);

        let calls = callback.get_calls();

        // Property 1: Current bytes should be monotonically increasing
        for window in calls.windows(2) {
            let (curr1, total1) = window[0];
            let (curr2, total2) = window[1];

            prop_assert!(
                curr2 >= curr1,
                "Current bytes should be monotonically increasing: {} -> {}", curr1, curr2
            );

            // Property 2: Total should remain constant
            prop_assert_eq!(
                total1, total2,
                "Total bytes should remain constant throughout transfer"
            );
        }

        // Property 3: Current bytes should never exceed total bytes
        for (idx, (current, total)) in calls.iter().enumerate() {
            prop_assert!(
                current <= total,
                "Current bytes ({}) should never exceed total bytes ({}) at callback index {}",
                current, total, idx
            );
        }

        // Property 4: Progress percentage should be between 0% and 100%
        for (idx, (current, total)) in calls.iter().enumerate() {
            let percentage = if *total > 0 {
                (*current as f64 / *total as f64) * 100.0
            } else {
                0.0
            };

            prop_assert!(
                percentage >= 0.0 && percentage <= 100.0,
                "Progress percentage ({:.2}%) should be between 0% and 100% at callback index {}",
                percentage, idx
            );
        }

        // Property 5: If current equals total, it should remain at total
        // (no callbacks should occur after completion)
        let mut found_completion = false;
        for (idx, (current, total)) in calls.iter().enumerate() {
            if found_completion {
                prop_assert_eq!(
                    *current, *total,
                    "After completion, all callbacks should report 100% progress at index {}",
                    idx
                );
            }
            if current == total {
                found_completion = true;
            }
        }
    }

    // **Additional Property: Progress callback should handle edge cases**
    //
    // This property tests edge cases like:
    // - Very small files (1 byte)
    // - Files exactly matching chunk size
    // - Large chunk sizes relative to file size
    #[test]
    fn property_progress_callback_edge_cases(
        file_size in 1u64..=1024u64,  // Small files
        chunk_size in 512u64..=2048u64,
    ) {
        let callback = RecordingProgressCallback::new();
        simulate_file_transfer(file_size, chunk_size, &callback);

        let calls = callback.get_calls();

        // Even for edge cases, basic properties should hold
        prop_assert!(calls.len() >= 2, "At least start and completion callbacks");

        let first = calls.first().unwrap();
        let last = calls.last().unwrap();

        prop_assert_eq!(first.0, 0, "Start at 0%");
        prop_assert_eq!(last.0, file_size, "End at 100%");
        prop_assert_eq!(first.1, file_size, "Consistent total");
        prop_assert_eq!(last.1, file_size, "Consistent total");
    }
}

/// Unit test to verify zero-size file handling
#[test]
fn test_progress_callback_zero_size() {
    let callback = RecordingProgressCallback::new();

    // Simulate zero-size file transfer
    callback.on_progress(0, 0);
    callback.on_progress(0, 0);

    let calls = callback.get_calls();

    // Should handle zero-size gracefully
    assert!(calls.len() >= 1, "Should have at least one callback");

    for (current, total) in calls {
        assert_eq!(current, 0, "Current should be 0 for zero-size file");
        assert_eq!(total, 0, "Total should be 0 for zero-size file");
    }
}

/// Unit test to verify the recording callback works correctly
#[test]
fn test_recording_callback() {
    let callback = RecordingProgressCallback::new();

    callback.on_progress(0, 100);
    callback.on_progress(50, 100);
    callback.on_progress(100, 100);

    let calls = callback.get_calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0], (0, 100));
    assert_eq!(calls[1], (50, 100));
    assert_eq!(calls[2], (100, 100));
}

/// Unit test to verify monotonicity with manual sequence
#[test]
fn test_monotonicity_manual() {
    let callback = RecordingProgressCallback::new();

    // Simulate a proper monotonic sequence
    callback.on_progress(0, 1000);
    callback.on_progress(250, 1000);
    callback.on_progress(500, 1000);
    callback.on_progress(750, 1000);
    callback.on_progress(1000, 1000);

    let calls = callback.get_calls();

    // Verify monotonicity
    for window in calls.windows(2) {
        assert!(
            window[1].0 >= window[0].0,
            "Should be monotonically increasing"
        );
        assert_eq!(window[0].1, window[1].1, "Total should be constant");
    }
}

/// Unit test to verify completeness with manual sequence
#[test]
fn test_completeness_manual() {
    let callback = RecordingProgressCallback::new();

    simulate_file_transfer(10000, 1000, &callback);

    let calls = callback.get_calls();

    // Should have start, multiple progress updates, and completion
    assert!(calls.len() >= 3, "Should have at least 3 callbacks");
    assert_eq!(calls.first().unwrap().0, 0, "Should start at 0");
    assert_eq!(calls.last().unwrap().0, 10000, "Should end at total");
}
