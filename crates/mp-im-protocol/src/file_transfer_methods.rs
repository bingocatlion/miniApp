//! Shared file-transfer RPC method classification.
//!
//! File transfer RPCs must use invokeWithoutUpdates semantics and must be
//! handled on file-transfer-only connections. Keep this list as the single
//! source of truth for client request construction and
//! server-side connection-role gates.

use crate::protocol::ApiMethodId;

/// Returns true when `method_id` belongs to the file-transfer RPC surface.
pub fn is_file_transfer_rpc_method_id(method_id: i32) -> bool {
    matches!(
        method_id,
        x if x == ApiMethodId::ApiFileGetFsConfig as i32
            || x == ApiMethodId::ApiFileCheckMd5 as i32
            || x == ApiMethodId::ApiFileUpload as i32
            || x == ApiMethodId::ApiFileDownload as i32
            || x == ApiMethodId::ApiFileMultipartInit as i32
            || x == ApiMethodId::ApiFileMultipartUploadPart as i32
            || x == ApiMethodId::ApiFileMultipartComplete as i32
            || x == ApiMethodId::ApiFileMultipartAbort as i32
            || x == ApiMethodId::ApiFilePresignedUpload as i32
            || x == ApiMethodId::ApiFilePresignedDownload as i32
            || x == ApiMethodId::ApiFilePresignedMultipartInit as i32
            || x == ApiMethodId::ApiFileConfirmUpload as i32
            || x == ApiMethodId::ApiFileConfirmMultipart as i32
            || x == ApiMethodId::ApiFilePresignedMultipartRefresh as i32
            || x == ApiMethodId::ApiUploadSavefilepart as i32
            || x == ApiMethodId::ApiUploadGetfile as i32
            || x == ApiMethodId::ApiUploadSavebigfilepart as i32
            || x == ApiMethodId::ApiUploadGetwebfile as i32
            || x == ApiMethodId::ApiUploadGetcdnfile as i32
            || x == ApiMethodId::ApiUploadReuploadcdnfile as i32
            || x == ApiMethodId::ApiUploadGetcdnfilehashes as i32
            || x == ApiMethodId::ApiUploadGetfilehashes as i32
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_file_transfer_rpc_method_id_covers_all_file_methods() {
        let method_ids = [
            ApiMethodId::ApiFileGetFsConfig as i32,
            ApiMethodId::ApiFileCheckMd5 as i32,
            ApiMethodId::ApiFileUpload as i32,
            ApiMethodId::ApiFileDownload as i32,
            ApiMethodId::ApiFileMultipartInit as i32,
            ApiMethodId::ApiFileMultipartUploadPart as i32,
            ApiMethodId::ApiFileMultipartComplete as i32,
            ApiMethodId::ApiFileMultipartAbort as i32,
            ApiMethodId::ApiFilePresignedUpload as i32,
            ApiMethodId::ApiFilePresignedDownload as i32,
            ApiMethodId::ApiFilePresignedMultipartInit as i32,
            ApiMethodId::ApiFileConfirmUpload as i32,
            ApiMethodId::ApiFileConfirmMultipart as i32,
            ApiMethodId::ApiFilePresignedMultipartRefresh as i32,
            ApiMethodId::ApiUploadSavefilepart as i32,
            ApiMethodId::ApiUploadGetfile as i32,
            ApiMethodId::ApiUploadSavebigfilepart as i32,
            ApiMethodId::ApiUploadGetwebfile as i32,
            ApiMethodId::ApiUploadGetcdnfile as i32,
            ApiMethodId::ApiUploadReuploadcdnfile as i32,
            ApiMethodId::ApiUploadGetcdnfilehashes as i32,
            ApiMethodId::ApiUploadGetfilehashes as i32,
        ];

        for method_id in method_ids {
            assert!(
                is_file_transfer_rpc_method_id(method_id),
                "method_id {method_id} must be classified as file-transfer RPC"
            );
        }
    }

    #[test]
    fn is_file_transfer_rpc_method_id_rejects_non_file_methods() {
        let non_file_method_ids = [
            ApiMethodId::ApiMessagesSendmessage as i32,
            ApiMethodId::ApiAuthImportwebtokenauthorization as i32,
            ApiMethodId::ApiUpdatesGetstate as i32,
            ApiMethodId::ApiMessagesGetdialogs as i32,
        ];

        for method_id in non_file_method_ids {
            assert!(
                !is_file_transfer_rpc_method_id(method_id),
                "method_id {method_id} must not be classified as file-transfer RPC"
            );
        }
    }
}
