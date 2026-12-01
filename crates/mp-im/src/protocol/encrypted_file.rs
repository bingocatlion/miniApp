//! Compatibility encrypted attachment references.

use std::time::Duration;

use im_protocol::protocol::{
    encrypted_file, input_encrypted_chat, input_encrypted_file, ApiMethodId, EncryptedFile,
    EncryptedFileCtor, MessagesUploadEncryptedFileRequest, MessagesUploadEncryptedFileResponse,
};
use im_protocol::server::rpc::RpcHandler;
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::legacy_numeric_id;

/// Builds a compatibility encrypted attachment reference for an authenticated host.
#[derive(Default)]
pub struct MessagesUploadEncryptedFileHandler;

impl MessagesUploadEncryptedFileHandler {
    /// Creates a compatibility handler.
    pub fn new() -> Self {
        Self
    }
}

impl RpcHandler for MessagesUploadEncryptedFileHandler {
    /// Encodes the legacy metadata for a supplied attachment reference.
    fn handle(&self, _context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = MessagesUploadEncryptedFileRequest::decode(params)
            .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
        let peer = request
            .peer
            .ok_or_else(|| bad_request("peer is required"))?;
        let file = request
            .file
            .ok_or_else(|| bad_request("file is required"))?;

        let Some(input_encrypted_chat::Kind::InputEncryptedChat(chat)) = peer.kind else {
            return Err(bad_request("invalid encrypted chat id"));
        };
        if chat.chat_id <= 0 {
            return Err(bad_request("invalid encrypted chat id"));
        }

        let (file_id, key_fingerprint) = match file.kind {
            Some(input_encrypted_file::Kind::InputEncryptedFileUploaded(file)) => {
                (file.id, file.key_fingerprint)
            }
            Some(input_encrypted_file::Kind::InputEncryptedFile(file)) => (file.id, 0),
            Some(input_encrypted_file::Kind::InputEncryptedFileBigUploaded(file)) => {
                (file.id, file.key_fingerprint)
            }
            _ => return Err(bad_request("unsupported encrypted file input")),
        };
        if file_id.trim().is_empty() {
            return Err(bad_request("file id must not be empty"));
        }

        let chat_id = chat.chat_id;
        Ok(MessagesUploadEncryptedFileResponse {
            result: Some(EncryptedFile {
                kind: Some(encrypted_file::Kind::EncryptedFile(EncryptedFileCtor {
                    id: legacy_numeric_id(&file_id),
                    access_hash: legacy_numeric_id(&format!("{chat_id}:{file_id}")),
                    size: 0,
                    dc_id: 0,
                    key_fingerprint,
                })),
            }),
        }
        .encode_to_vec())
    }

    /// Returns the compatibility method ID used by the host registry.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesUploadencryptedfile as i32
    }

    /// Retains the compatibility RPC deadline.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Preserves the compatibility response for invalid request fields.
fn bad_request(message: &str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        InputEncryptedChat, InputEncryptedChatCtor, InputEncryptedFile,
        InputEncryptedFileBigUploadedCtor, InputEncryptedFileCtor, InputEncryptedFileUploadedCtor,
    };

    fn context() -> RpcContext {
        RpcContext::builder()
            .connection_id("file-test".into())
            .session_id(1)
            .device_id(3)
            .user_id(Some(2))
            .request_id(1)
            .method_id(ApiMethodId::ApiMessagesUploadencryptedfile as i32)
            .build()
    }

    fn request(chat_id: i32, file: input_encrypted_file::Kind) -> Vec<u8> {
        MessagesUploadEncryptedFileRequest {
            peer: Some(InputEncryptedChat {
                kind: Some(input_encrypted_chat::Kind::InputEncryptedChat(
                    InputEncryptedChatCtor {
                        chat_id,
                        access_hash: 99,
                    },
                )),
            }),
            file: Some(InputEncryptedFile { kind: Some(file) }),
        }
        .encode_to_vec()
    }

    #[test]
    fn rejects_a_blank_file_reference_before_deriving_metadata() {
        let input = request(
            88,
            input_encrypted_file::Kind::InputEncryptedFileUploaded(
                InputEncryptedFileUploadedCtor {
                    id: " \t".into(),
                    ..Default::default()
                },
            ),
        );
        assert!(matches!(
            MessagesUploadEncryptedFileHandler::new().handle(&context(), &input),
            Err(ProtocolError::RpcError { code: 400, message }) if message == "file id must not be empty"
        ));
    }

    #[test]
    fn preserves_the_legacy_file_id_chat_hash_and_fingerprint_for_each_selector() {
        let id = "backend-file-123";
        let cases = [
            (
                88,
                input_encrypted_file::Kind::InputEncryptedFileUploaded(
                    InputEncryptedFileUploadedCtor {
                        id: id.into(),
                        key_fingerprint: 7,
                        ..Default::default()
                    },
                ),
                4_277_996_666_576_466_975,
                7,
            ),
            (
                89,
                input_encrypted_file::Kind::InputEncryptedFileBigUploaded(
                    InputEncryptedFileBigUploadedCtor {
                        id: id.into(),
                        key_fingerprint: -3,
                        ..Default::default()
                    },
                ),
                2_495_197_264_426_249_784,
                -3,
            ),
            (
                88,
                input_encrypted_file::Kind::InputEncryptedFile(InputEncryptedFileCtor {
                    id: id.into(),
                    access_hash: "1".into(),
                }),
                4_277_996_666_576_466_975,
                0,
            ),
        ];
        for (chat_id, input, access_hash, key_fingerprint) in cases {
            let reply = MessagesUploadEncryptedFileHandler::new()
                .handle(&context(), &request(chat_id, input))
                .unwrap();
            let metadata = MessagesUploadEncryptedFileResponse::decode(reply.as_slice()).unwrap();
            assert_eq!(
                metadata.result,
                Some(EncryptedFile {
                    kind: Some(encrypted_file::Kind::EncryptedFile(EncryptedFileCtor {
                        id: 730_749_299_053_709_955,
                        access_hash,
                        size: 0,
                        dc_id: 0,
                        key_fingerprint,
                    })),
                })
            );
        }
    }
}
