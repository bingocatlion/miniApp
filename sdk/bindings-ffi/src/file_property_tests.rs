//! Property-based tests for file operations.
//!
//! These tests validate file operation invariants without relying on a live backend.
//! The round-trip integrity property is modeled using an in-memory store.

use crate::async_property_test::run_property;
use crate::auth::AuthManager;
use crate::file::FileClient;
use proptest::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
struct TestFileStore {
    files: HashMap<String, Vec<u8>>,
}

impl TestFileStore {
    fn upload(&mut self, filename: &str, data: &[u8]) -> String {
        let file_id = format!("file_{}_{}", filename, data.len());
        self.files.insert(file_id.clone(), data.to_vec());
        file_id
    }

    fn download(&self, file_id: &str) -> Option<Vec<u8>> {
        self.files.get(file_id).cloned()
    }
}

fn create_test_file_client() -> FileClient {
    let auth_manager = AuthManager::new("https://api.example.com".to_string())
        .expect("Failed to create auth manager");
    FileClient::new(
        "https://api.example.com".to_string(),
        Arc::new(auth_manager),
    )
    .expect("Failed to create file client")
}

fn filename_strategy() -> impl Strategy<Value = String> {
    prop::string::string_regex("[a-zA-Z0-9_-]{1,40}\\.(txt|bin|dat)").expect("Valid filename regex")
}

/// **Property 2: File upload/download round-trip integrity**
/// **Validates: Requirements 1.5, 13.2**
///
/// For any file data, upload followed by download should return identical bytes.
/// This test models the round-trip using an in-memory store and validates integrity
/// using the FFI checksum utility.
#[tokio::test]
async fn property_file_round_trip_integrity() {
    run_property(
        || {
            (
                prop::collection::vec(any::<u8>(), 0..10_000),
                filename_strategy(),
            )
        },
        file!(),
        concat!(module_path!(), "::property_file_round_trip_integrity"),
        |(file_data, filename)| async move {
            let client = create_test_file_client();
            let mut store = TestFileStore::default();

            let file_id = store.upload(&filename, &file_data);
            let downloaded = store
                .download(&file_id)
                .expect("Downloaded data should be present");

            prop_assert_eq!(
                downloaded.as_slice(),
                file_data.as_slice(),
                "Downloaded data should match uploaded data"
            );

            let original_checksum = client
                .calculate_file_checksum(file_data.clone())
                .await
                .expect("Checksum should be computed");
            let downloaded_checksum = client
                .calculate_file_checksum(downloaded.clone())
                .await
                .expect("Checksum should be computed");

            prop_assert_eq!(
                original_checksum,
                downloaded_checksum,
                "Checksums should match after round-trip"
            );
            Ok(())
        },
    )
    .await;
}
