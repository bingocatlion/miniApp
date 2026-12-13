//! Attachment binding through the normal negotiated PLAIN send path and restricted database.

use super::{bound_server, connection, expect_error, invoke, restricted_pool, Scalar};
use diesel::{
    sql_types::{BigInt, Binary, Nullable, Text, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use im_protocol::protocol::{
    api_response, message_content, message_envelope, uk_update, ApiMethodId, ConversationKind,
    ConversationRef, FileRef, MediaAttributes, MediaContent, MediaType, MessageContent,
    MessageEnvelope, MessagesSendRequest, MessagesSendResponse,
};
use im_protocol::server::session_auth::Wire2SessionAuth;
use mp_im::envelope::{
    attachment::read_attachment, send::dm_conversation_id, sync::with_envelope_scope,
    EnvelopeStorageError,
};
use mp_im::protocol::auth_scope::AuthSessionScope;
use mp_im::protocol::websocket::gateway::{Wire2WebSocketConfig, Wire2WebSocketGateway};
use mp_im::updates::config::UpdatesConfig;
use prost::Message;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Verifies object bytes, immutable retry, message authorization and ranges against loopback S3.
#[cfg(feature = "gateway-bin")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a provisioned disposable loopback MinIO bucket"]
async fn should_transfer_verified_object_bytes_through_shared_attachment_rpcs() {
    use diesel::connection::SimpleConnection;
    use im_protocol::protocol::{
        FileDownloadRequest, FileDownloadResponse, FileUploadRequest, FileUploadResponse,
    };
    use mp_im::protocol::{
        attachment_file::{AttachmentFileHost, AttachmentS3Config},
        file_access::register_direct_upload_handlers,
        file_multipart::register_multipart_handlers,
        file_transfer::{FileDownloadHandler, FileUploadHandler},
    };

    // Given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let endpoint = std::env::var("MP_TEST_ATTACHMENT_S3_ENDPOINT").unwrap();
    let bucket = std::env::var("MP_TEST_ATTACHMENT_S3_BUCKET").unwrap();
    assert!(endpoint.starts_with("http://127.0.0.1:") && bucket.starts_with("web-im-attach-"));
    let file_pool = pool.clone();
    let absent_bucket = format!("{bucket}-absent");
    let files = Arc::new(
        tokio::task::spawn_blocking(move || {
            AttachmentFileHost::new(
                file_pool,
                AttachmentS3Config {
                    endpoint,
                    bucket,
                    region: "us-east-1".into(),
                    access_key: std::env::var("MP_TEST_ATTACHMENT_S3_ACCESS_KEY").unwrap(),
                    secret_key: std::env::var("MP_TEST_ATTACHMENT_S3_SECRET_KEY").unwrap(),
                },
            )
        })
        .await
        .unwrap()
        .unwrap(),
    );
    let (mut file_server, uploader, _, _) =
        super::bound_link(pool.clone(), actor.clone(), 0x78).await;
    file_server
        .rpc_server_mut()
        .register_handler(Box::new(FileUploadHandler::new(files.clone())));
    file_server
        .rpc_server_mut()
        .register_handler(Box::new(FileDownloadHandler::new(files.clone())));
    register_multipart_handlers(file_server.rpc_server_mut(), files.clone());
    register_direct_upload_handlers(file_server.rpc_server_mut(), files.clone());
    let recipient = AuthSessionScope {
        user_id: actor.user_id + 1,
        ..actor.clone()
    };
    let (mut peer_server, peer, _, _) = super::bound_link(pool.clone(), recipient, 0x77).await;
    peer_server
        .rpc_server_mut()
        .register_handler(Box::new(FileDownloadHandler::new(files.clone())));
    register_multipart_handlers(peer_server.rpc_server_mut(), files.clone());
    register_direct_upload_handlers(peer_server.rpc_server_mut(), files.clone());
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(
            super::AlreadyBoundAuthority,
        ))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| Ok(()),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            4700,
            Vec::new()
        )
        .await
        .success
    );
    let bytes = b"fixture data from actual object storage";
    let conversation = private_conversation(&actor);
    let request = FileUploadRequest {
        bucket: "private".into(),
        filename: "fixture.bin".into(),
        data: bytes.to_vec(),
        client_file_id: Uuid::new_v4().to_string(),
        conversation: Some(conversation.clone()),
        ..Default::default()
    };

    // When
    let uploaded = invoke_file(
        &file_server,
        &uploader,
        ApiMethodId::ApiFileUpload,
        4701,
        request.encode_to_vec(),
    )
    .await;

    // Then
    let Some(api_response::Result::Data(data)) = uploaded.result else {
        panic!("upload result required: {uploaded:?}");
    };
    let uploaded = FileUploadResponse::decode(data.as_slice()).unwrap();
    assert_eq!(uploaded.file_size, bytes.len() as i64);
    assert!(uploaded.download_url.is_none());
    assert_eq!(
        uploaded.verified_mime_type.as_deref(),
        Some("application/octet-stream")
    );
    let id = Uuid::parse_str(&uploaded.file_id).unwrap();
    assert_eq!(uploaded.storage_path, uploaded.file_id);
    let retry = invoke_file(
        &file_server,
        &uploader,
        ApiMethodId::ApiFileUpload,
        4702,
        request.encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(data)) = retry.result else {
        panic!("upload retry result required: {retry:?}");
    };
    assert_eq!(
        FileUploadResponse::decode(data.as_slice()).unwrap(),
        uploaded
    );
    let legacy_webm = FileUploadRequest {
        client_file_id: Uuid::new_v4().to_string(),
        filename: "recording.webm".into(),
        data: vec![
            0x1a, 0x45, 0xdf, 0xa3, 0x87, 0x42, 0x82, 0x84, b'w', b'e', b'b', b'm', 0x18, 0x53,
            0x80, 0x67, 0x8a, 0x16, 0x54, 0xae, 0x6b, 0x85, 0xae, 0x83, 0x83, 0x81, 0x02,
        ],
        ..request.clone()
    };
    let original = upload_fixture(&file_server, &uploader, 4690, &legacy_webm).await;
    assert_eq!(original.verified_mime_type.as_deref(), Some("audio/webm"));
    let legacy_id = Uuid::parse_str(&original.file_id).unwrap();
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET mime_type='application/octet-stream' WHERE id=$1",
    )
    .bind::<SqlUuid, _>(legacy_id)
    .execute(&mut connection())
    .unwrap();
    let replay = upload_fixture(&file_server, &uploader, 4691, &legacy_webm).await;
    assert_eq!(replay.file_id, original.file_id);
    assert_eq!(
        replay.verified_mime_type.as_deref(),
        Some("application/octet-stream")
    );
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET verified_at=NULL,sha256=NULL WHERE id=$1",
    )
    .bind::<SqlUuid, _>(legacy_id)
    .execute(&mut connection())
    .unwrap();
    let recovered_webm = upload_fixture(&file_server, &uploader, 4692, &legacy_webm).await;
    assert_eq!(recovered_webm, original);
    expire_staged_object(&mut connection(), legacy_id);
    let legacy_store = files.clone();
    let legacy_scope = actor.clone();
    let reclaimed = tokio::task::spawn_blocking(move || {
        legacy_store.reclaim_expired(legacy_scope.tenant_id, legacy_scope.app_id)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reclaimed, 1, "the WebM replay object must be reclaimed");
    // The object is present after storage succeeds, even if the confirmation transaction was lost.
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET verified_at=NULL,sha256=NULL WHERE id=$1",
    )
    .bind::<SqlUuid, _>(id)
    .execute(&mut connection())
    .unwrap();
    let recovered = invoke_file(
        &file_server,
        &uploader,
        ApiMethodId::ApiFileUpload,
        4708,
        request.encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(data)) = recovered.result else {
        panic!("upload must recover its existing object: {recovered:?}");
    };
    assert_eq!(
        FileUploadResponse::decode(data.as_slice()).unwrap(),
        uploaded
    );
    let changed = FileUploadRequest {
        data: vec![0; bytes.len()],
        ..request.clone()
    };
    let conflict = invoke_file(
        &file_server,
        &uploader,
        ApiMethodId::ApiFileUpload,
        4703,
        changed.encode_to_vec(),
    )
    .await;
    expect_error(conflict, 409, "ATTACHMENT_UPLOAD_CONFLICT");

    let full = FileDownloadRequest {
        bucket: Some("private".into()),
        file_id: id.to_string(),
        ..Default::default()
    };
    let premature = invoke_file(
        &peer_server,
        &peer,
        ApiMethodId::ApiFileDownload,
        4704,
        full.encode_to_vec(),
    )
    .await;
    expect_error(premature, 404, "ATTACHMENT_NOT_AVAILABLE");
    let mut send = attachment_request(conversation, id, 14701);
    let Some(message_envelope::Payload::Plain(content)) = send.envelopes[0].payload.as_mut() else {
        panic!("fixture must send PLAIN");
    };
    let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
        panic!("fixture must send media");
    };
    media.r#type = MediaType::File as i32;
    let sent = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesSend,
        4705,
        send.encode_to_vec(),
    )
    .await;
    assert!(sent.success, "{sent:?}");
    let downloaded = invoke_file(
        &file_server,
        &uploader,
        ApiMethodId::ApiFileDownload,
        4706,
        full.encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(data)) = downloaded.result else {
        panic!("download result required: {downloaded:?}");
    };
    let downloaded = FileDownloadResponse::decode(data.as_slice()).unwrap();
    assert_eq!(downloaded.data, bytes);
    assert_eq!(
        downloaded.content_type.as_deref(),
        Some("application/octet-stream")
    );
    let range = FileDownloadRequest {
        range_start: Some(5),
        range_end: Some(11),
        ..full.clone()
    };
    let partial = invoke_file(
        &peer_server,
        &peer,
        ApiMethodId::ApiFileDownload,
        4707,
        range.encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(data)) = partial.result else {
        panic!("range result required: {partial:?}");
    };
    let partial = FileDownloadResponse::decode(data.as_slice()).unwrap();
    assert!(partial.is_partial);
    assert_eq!(
        (partial.range_start, partial.range_end, partial.total_size),
        (Some(5), Some(11), Some(bytes.len() as i64))
    );
    assert_eq!(partial.data, bytes[5..=11]);
    let out_of_bounds = FileDownloadRequest {
        range_start: Some(bytes.len() as i64),
        range_end: Some(bytes.len() as i64 + 1),
        ..full.clone()
    };
    let rejected = invoke_file(
        &peer_server,
        &peer,
        ApiMethodId::ApiFileDownload,
        4709,
        out_of_bounds.encode_to_vec(),
    )
    .await;
    expect_error(rejected, 416, "ATTACHMENT_RANGE_INVALID");
    let wrong_bucket = FileDownloadRequest {
        bucket: Some("unconfigured-bucket".into()),
        ..full
    };
    let rejected = invoke_file(
        &peer_server,
        &peer,
        ApiMethodId::ApiFileDownload,
        4710,
        wrong_bucket.encode_to_vec(),
    )
    .await;
    expect_error(rejected, 400, "ATTACHMENT_BUCKET_INVALID");

    let unused_request = FileUploadRequest {
        client_file_id: Uuid::new_v4().to_string(),
        ..request.clone()
    };
    let unused = upload_fixture(&file_server, &uploader, 4711, &unused_request).await;
    let active_request = FileUploadRequest {
        client_file_id: Uuid::new_v4().to_string(),
        ..request
    };
    let active = upload_fixture(&file_server, &uploader, 4712, &active_request).await;
    let expiry = "UPDATE ab_im.im_attachment_objects
                  SET created_at=now()-interval '3 minutes',
                      stage_expires_at=now()-interval '1 minute',
                      verified_at=now()-interval '2 minutes' WHERE id=$1";
    let mut owner = connection();
    for file_id in [&uploaded.file_id, &unused.file_id] {
        diesel::sql_query(expiry)
            .bind::<SqlUuid, _>(Uuid::parse_str(file_id).unwrap())
            .execute(&mut owner)
            .unwrap();
    }
    let tenant_id = actor.tenant_id;
    let app_id = actor.app_id;
    let unused_id = Uuid::parse_str(&unused.file_id).unwrap();
    let sweep = || {
        let host = files.clone();
        tokio::task::spawn_blocking(move || host.reclaim_expired(tenant_id, app_id).unwrap())
    };
    let scoped = files.clone();
    tokio::task::spawn_blocking(move || {
        assert_eq!(scoped.reclaim_expired(tenant_id, 902).unwrap(), 0);
        assert!(scoped.reclaim_expired(Uuid::nil(), app_id).is_err());
    })
    .await
    .unwrap();
    tokio::task::spawn_blocking(move || {
        let unavailable = AttachmentFileHost::new(
            pool,
            AttachmentS3Config {
                endpoint: std::env::var("MP_TEST_ATTACHMENT_S3_ENDPOINT").unwrap(),
                bucket: absent_bucket,
                region: "us-east-1".into(),
                access_key: std::env::var("MP_TEST_ATTACHMENT_S3_ACCESS_KEY").unwrap(),
                secret_key: std::env::var("MP_TEST_ATTACHMENT_S3_SECRET_KEY").unwrap(),
            },
        )
        .unwrap();
        assert!(unavailable.reclaim_expired(tenant_id, app_id).is_err());
    })
    .await
    .unwrap();
    owner.batch_execute("BEGIN").unwrap();
    assert_eq!(
        diesel::sql_query("SELECT count(*) AS value FROM (SELECT id FROM ab_im.im_attachment_objects WHERE id=$1 FOR UPDATE) AS locked")
            .bind::<SqlUuid, _>(unused_id)
            .get_result::<Scalar>(&mut owner).unwrap().value,
        1,
        "a storage failure must preserve the reservation"
    );
    assert_eq!(
        sweep().await.unwrap(),
        0,
        "another writer holds the reservation"
    );
    owner.batch_execute("ROLLBACK").unwrap();
    assert_eq!(
        sweep().await.unwrap(),
        1,
        "expired unused object must be reclaimed"
    );
    assert_eq!(
        sweep().await.unwrap(),
        0,
        "a repeat sweep must be idempotent"
    );
    for (file_id, expected) in [
        (&uploaded.file_id, 1),
        (&unused.file_id, 0),
        (&active.file_id, 1),
    ] {
        let count = diesel::sql_query(
            "SELECT count(*) AS value FROM ab_im.im_attachment_objects WHERE id=$1",
        )
        .bind::<SqlUuid, _>(Uuid::parse_str(file_id).unwrap())
        .get_result::<Scalar>(&mut owner)
        .unwrap();
        assert_eq!(count.value, expected);
    }
    let retained = invoke_file(
        &peer_server,
        &peer,
        ApiMethodId::ApiFileDownload,
        4713,
        FileDownloadRequest {
            bucket: Some("private".into()),
            file_id: uploaded.file_id.clone(),
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(retained)) = retained.result else {
        panic!("committed attachment must remain downloadable: {retained:?}");
    };
    assert_eq!(
        FileDownloadResponse::decode(retained.as_slice())
            .unwrap()
            .data,
        bytes
    );
    let reissued = upload_fixture(&file_server, &uploader, 4714, &unused_request).await;
    assert_ne!(
        reissued.file_id, unused.file_id,
        "expired receipt must never identify new bytes"
    );
    println!(
        "retained attachment IDs: {} {} {}",
        uploaded.file_id, active.file_id, reissued.file_id
    );
    let stalled = verify_multipart(
        &server,
        &actor,
        &file_server,
        &uploader,
        &peer_server,
        &peer,
    )
    .await;
    assert_eq!(staged_chunks(&mut owner, stalled), 1);
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET created_at=now()-interval '3 minutes',
          stage_expires_at=now()-interval '1 minute' WHERE id=$1",
    )
    .bind::<SqlUuid, _>(stalled)
    .execute(&mut owner)
    .unwrap();
    assert_eq!(sweep().await.unwrap(), 1);
    assert_eq!(staged_chunks(&mut owner, stalled), 0);
    let direct = verify_direct_upload(
        &server,
        &actor,
        &file_server,
        &uploader,
        &peer_server,
        &peer,
    )
    .await;
    diesel::sql_query(expiry)
        .bind::<SqlUuid, _>(direct)
        .execute(&mut owner)
        .unwrap();
    assert_eq!(
        sweep().await.unwrap(),
        1,
        "expired direct staging key must be removed"
    );
    assert_eq!(
        sweep().await.unwrap(),
        0,
        "committed direct object must remain referenced"
    );
    println!("committed direct attachment ID: {direct}");
    let direct_multipart = verify_presigned_multipart(
        &server,
        &actor,
        &file_server,
        &uploader,
        &peer_server,
        &peer,
    )
    .await;
    diesel::sql_query(expiry)
        .bind::<SqlUuid, _>(direct_multipart)
        .execute(&mut owner)
        .unwrap();
    assert_eq!(
        sweep().await.unwrap(),
        1,
        "direct multipart staging key must be removed"
    );
    assert_eq!(
        sweep().await.unwrap(),
        0,
        "committed direct multipart object must be retained"
    );
    println!("committed direct multipart attachment ID: {direct_multipart}");
}

/// Exercises signed direct multipart PUT, scoped confirmation, and committed attachment access.
#[cfg(feature = "gateway-bin")]
async fn verify_presigned_multipart(
    messages: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    actor: &AuthSessionScope,
    files: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    uploader: &AuthSessionScope,
    peer_files: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    peer: &AuthSessionScope,
) -> Uuid {
    use im_protocol::protocol::{
        FileConfirmMultipartRequest, FileConfirmMultipartResponse, FileDownloadRequest,
        FileDownloadResponse, FileMultipartAbortRequest, FileMultipartAbortResponse, FilePartInfo,
        FilePresignedMultipartInitRequest, FilePresignedMultipartInitResponse,
        FilePresignedMultipartRefreshRequest, FilePresignedMultipartRefreshResponse,
    };
    use sha2::{Digest, Sha256};
    let bytes = vec![0x73; 5 * 1024 * 1024 + 23];
    let target = private_conversation(actor);
    let request = FilePresignedMultipartInitRequest {
        bucket: "private".into(),
        filename: "direct-multipart.bin".into(),
        size: bytes.len() as i64,
        client_file_id: Uuid::new_v4().to_string(),
        sha256: Some(Sha256::digest(&bytes).to_vec()),
        conversation: Some(target.clone()),
        ..Default::default()
    };
    let signed = require_response::<FilePresignedMultipartInitResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFilePresignedMultipartInit,
            4801,
            request.encode_to_vec(),
        )
        .await,
        "initialize a scoped presigned multipart attachment",
    );
    assert_eq!(signed.total_parts, 2);
    assert_eq!(signed.part_size, 5 * 1024 * 1024);
    assert_eq!(signed.part_urls.len(), 2);
    for (index, part) in signed.part_urls.iter().enumerate() {
        let url = reqwest::Url::parse(&part.upload_url).unwrap();
        let endpoint = std::env::var("MP_TEST_ATTACHMENT_S3_ENDPOINT").unwrap();
        assert_eq!(
            url.origin(),
            reqwest::Url::parse(&endpoint).unwrap().origin()
        );
        assert_eq!(part.part_number, index as i32 + 1);
        assert!(url
            .query_pairs()
            .any(|(name, value)| name == "partNumber" && value == part.part_number.to_string()));
        assert!(url
            .query_pairs()
            .any(|(name, value)| name == "uploadId" && !value.is_empty()));
    }
    let id = Uuid::parse_str(&signed.file_id).unwrap();
    let refresh = FilePresignedMultipartRefreshRequest {
        bucket: "private".into(),
        file_id: signed.file_id.clone(),
        upload_id: signed.upload_id.clone(),
        part_numbers: vec![2],
        expires_in: Some(30),
    };
    let refresh_method = ApiMethodId::ApiFilePresignedMultipartRefresh;
    expect_error(
        invoke_file(
            peer_files,
            peer,
            refresh_method,
            4802,
            refresh.encode_to_vec(),
        )
        .await,
        404,
        "ATTACHMENT_NOT_AVAILABLE",
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert!(client
        .put(&signed.part_urls[1].upload_url)
        .body(vec![0x73; 24])
        .send()
        .await
        .unwrap()
        .status()
        .is_client_error());
    let first = client
        .put(&signed.part_urls[0].upload_url)
        .body(bytes[..signed.part_size as usize].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), reqwest::StatusCode::OK);
    let etag = |response: &reqwest::Response| {
        response
            .headers()
            .get(reqwest::header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    };
    let first_part = FilePartInfo {
        part_number: 1,
        etag: etag(&first),
        size: Some(signed.part_size as i64),
    };
    let retried = require_response::<FilePresignedMultipartInitResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFilePresignedMultipartInit,
            4803,
            request.encode_to_vec(),
        )
        .await,
        "resume direct multipart initialization",
    );
    assert_eq!(
        (&retried.file_id, &retried.upload_id),
        (&signed.file_id, &signed.upload_id)
    );
    let refreshed = require_response::<FilePresignedMultipartRefreshResponse>(
        invoke_file(
            files,
            uploader,
            refresh_method,
            4804,
            refresh.encode_to_vec(),
        )
        .await,
        "renew only the missing part",
    );
    assert_eq!(refreshed.part_urls.len(), 1);
    assert_eq!(refreshed.part_urls[0].part_number, 2);
    let second = client
        .put(&refreshed.part_urls[0].upload_url)
        .body(bytes[signed.part_size as usize..].to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::OK);
    let mut confirmation = FileConfirmMultipartRequest {
        bucket: "private".into(),
        file_id: signed.file_id.clone(),
        upload_id: signed.upload_id,
        parts: vec![
            first_part,
            FilePartInfo {
                part_number: 2,
                etag: "incorrect".into(),
                size: Some(23),
            },
        ],
        ..Default::default()
    };
    let confirm = ApiMethodId::ApiFileConfirmMultipart;
    expect_error(
        invoke_file(
            peer_files,
            peer,
            confirm,
            4805,
            confirmation.encode_to_vec(),
        )
        .await,
        404,
        "ATTACHMENT_NOT_AVAILABLE",
    );
    expect_error(
        invoke_file(files, uploader, confirm, 4806, confirmation.encode_to_vec()).await,
        409,
        "ATTACHMENT_PART_CONFLICT",
    );
    confirmation.parts[1].etag = etag(&second);
    for nonce in [4807, 4808] {
        let result = require_response::<FileConfirmMultipartResponse>(
            invoke_file(
                files,
                uploader,
                confirm,
                nonce,
                confirmation.encode_to_vec(),
            )
            .await,
            "confirm the same multipart object",
        );
        assert_eq!(result.file_id, signed.file_id);
        assert_eq!(result.status, "completed");
        assert_eq!(
            result.verified_mime_type.as_deref(),
            Some("application/octet-stream")
        );
    }
    let mut send = attachment_request(target, id, 15002);
    let Some(message_envelope::Payload::Plain(content)) = send.envelopes[0].payload.as_mut() else {
        unreachable!()
    };
    let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
        unreachable!()
    };
    media.r#type = MediaType::File as i32;
    assert!(
        invoke(
            messages,
            actor,
            ApiMethodId::ApiMessagesSend,
            4809,
            send.encode_to_vec()
        )
        .await
        .success
    );
    let range = FileDownloadRequest {
        bucket: Some("private".into()),
        file_id: signed.file_id,
        range_start: Some(signed.part_size as i64 - 4),
        range_end: Some(signed.part_size as i64 + 8),
        ..Default::default()
    };
    let read = require_response::<FileDownloadResponse>(
        invoke_file(
            peer_files,
            peer,
            ApiMethodId::ApiFileDownload,
            4810,
            range.encode_to_vec(),
        )
        .await,
        "download across the committed part boundary",
    );
    assert_eq!(
        read.data,
        bytes[signed.part_size as usize - 4..signed.part_size as usize + 9]
    );

    let abort_request = FilePresignedMultipartInitRequest {
        client_file_id: Uuid::new_v4().to_string(),
        ..request
    };
    let abandoned = require_response::<FilePresignedMultipartInitResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFilePresignedMultipartInit,
            4811,
            abort_request.encode_to_vec(),
        )
        .await,
        "reserve an upload for cancellation",
    );
    let abort_request = FileMultipartAbortRequest {
        bucket: "private".into(),
        file_id: abandoned.file_id,
        upload_id: abandoned.upload_id,
    };
    let aborted = require_response::<FileMultipartAbortResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFileMultipartAbort,
            4812,
            abort_request.encode_to_vec(),
        )
        .await,
        "abort uncommitted storage parts",
    );
    assert!(aborted.success);
    assert!(client
        .put(&abandoned.part_urls[1].upload_url)
        .body(vec![0x73; 23])
        .send()
        .await
        .unwrap()
        .status()
        .is_client_error());
    id
}

/// Exercises constrained, write-once direct PUT and scoped confirmation against actual MinIO.
#[cfg(feature = "gateway-bin")]
async fn verify_direct_upload(
    messages: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    actor: &AuthSessionScope,
    files: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    uploader: &AuthSessionScope,
    peer_files: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    peer: &AuthSessionScope,
) -> Uuid {
    use im_protocol::protocol::{
        FileConfirmUploadRequest, FileConfirmUploadResponse, FileDownloadRequest,
        FileDownloadResponse, FilePresignedUploadRequest, FilePresignedUploadResponse,
    };
    use sha2::{Digest, Sha256};
    let bytes = vec![0x52; 300_001];
    let target = private_conversation(actor);
    let request = FilePresignedUploadRequest {
        bucket: "private".into(),
        filename: "direct.bin".into(),
        size: bytes.len() as i64,
        client_file_id: Uuid::new_v4().to_string(),
        sha256: Some(Sha256::digest(&bytes).to_vec()),
        conversation: Some(target.clone()),
        ..Default::default()
    };
    let signed = require_response::<FilePresignedUploadResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFilePresignedUpload,
            4751,
            request.encode_to_vec(),
        )
        .await,
        "presigned direct upload",
    );
    let id = Uuid::parse_str(&signed.file_id).unwrap();
    let url = reqwest::Url::parse(&signed.upload_url).expect("well-formed presigned URL");
    let endpoint = std::env::var("MP_TEST_ATTACHMENT_S3_ENDPOINT").unwrap();
    assert_eq!(
        url.origin(),
        reqwest::Url::parse(&endpoint).unwrap().origin()
    );
    assert!(url.path().contains("/im-attachment-staging/"));
    assert_eq!(signed.method, "PUT");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!((now..=now + 120).contains(&signed.expires_at));
    assert_eq!(
        signed.required_headers.get("content-length"),
        Some(&bytes.len().to_string())
    );
    assert!(signed
        .required_headers
        .contains_key("x-amz-checksum-sha256"));
    assert_eq!(
        signed
            .required_headers
            .get("if-none-match")
            .map(String::as_str),
        Some("*")
    );
    let confirmation = FileConfirmUploadRequest {
        bucket: "private".into(),
        file_id: signed.file_id,
        ..Default::default()
    };
    let method = ApiMethodId::ApiFileConfirmUpload;
    expect_error(
        invoke_file(files, uploader, method, 4752, confirmation.encode_to_vec()).await,
        409,
        "ATTACHMENT_UPLOAD_INCOMPLETE",
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let put = |url: reqwest::Url, bytes: Vec<u8>| {
        let mut request = client.put(url).body(bytes);
        for (name, value) in &signed.required_headers {
            request = request.header(name, value);
        }
        request.send()
    };
    assert!(client
        .put(url.clone())
        .body(bytes.clone())
        .send()
        .await
        .unwrap()
        .status()
        .is_client_error());
    assert!(put(url.clone(), vec![0x25; bytes.len()])
        .await
        .unwrap()
        .status()
        .is_client_error());
    let mut wrong = url.clone();
    wrong
        .path_segments_mut()
        .unwrap()
        .pop()
        .push(&Uuid::new_v4().to_string());
    assert!(put(wrong, bytes.clone())
        .await
        .unwrap()
        .status()
        .is_client_error());
    let uploaded = put(url.clone(), bytes.clone()).await.unwrap();
    assert!(
        uploaded.status().is_success(),
        "signed direct PUT failed: {}",
        uploaded.status()
    );
    let etag = uploaded
        .headers()
        .get(reqwest::header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        put(url, bytes.clone()).await.unwrap().status(),
        reqwest::StatusCode::PRECONDITION_FAILED
    );
    expect_error(
        invoke_file(peer_files, peer, method, 4753, confirmation.encode_to_vec()).await,
        404,
        "ATTACHMENT_NOT_AVAILABLE",
    );
    let wrong_etag = FileConfirmUploadRequest {
        etag: Some("mismatched".into()),
        ..confirmation.clone()
    };
    expect_error(
        invoke_file(files, uploader, method, 4758, wrong_etag.encode_to_vec()).await,
        409,
        "ATTACHMENT_ETAG_MISMATCH",
    );
    let confirmation = FileConfirmUploadRequest {
        etag: Some(etag),
        ..confirmation
    };
    for nonce in [4754, 4755] {
        let confirmed = require_response::<FileConfirmUploadResponse>(
            invoke_file(files, uploader, method, nonce, confirmation.encode_to_vec()).await,
            "verify direct PUT",
        );
        assert_eq!(confirmed.status, "completed");
        assert_eq!(confirmed.file_id, id.to_string());
        assert_eq!(
            confirmed.verified_mime_type.as_deref(),
            Some("application/octet-stream")
        );
    }
    let mut send = attachment_request(target, id, 15001);
    let Some(message_envelope::Payload::Plain(content)) = send.envelopes[0].payload.as_mut() else {
        unreachable!()
    };
    let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
        unreachable!()
    };
    media.r#type = MediaType::File as i32;
    assert!(
        invoke(
            messages,
            actor,
            ApiMethodId::ApiMessagesSend,
            4756,
            send.encode_to_vec()
        )
        .await
        .success
    );
    let range = FileDownloadRequest {
        bucket: Some("private".into()),
        file_id: id.to_string(),
        range_start: Some(200_019),
        range_end: Some(300_000),
        ..Default::default()
    };
    let download = require_response::<FileDownloadResponse>(
        invoke_file(
            peer_files,
            peer,
            ApiMethodId::ApiFileDownload,
            4757,
            range.encode_to_vec(),
        )
        .await,
        "read committed direct object",
    );
    assert_eq!(download.data, bytes[200_019..]);
    let short = FilePresignedUploadRequest {
        expires_in: Some(1),
        client_file_id: Uuid::new_v4().to_string(),
        ..request
    };
    let short = require_response::<FilePresignedUploadResponse>(
        invoke_file(
            files,
            uploader,
            ApiMethodId::ApiFilePresignedUpload,
            4759,
            short.encode_to_vec(),
        )
        .await,
        "one-second direct upload grant",
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let wait = (short.expires_at as u64).saturating_sub(now) + 1;
    tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
    let mut expired = client.put(short.upload_url).body(bytes);
    for (name, value) in short.required_headers {
        expired = expired.header(name, value);
    }
    assert!(
        expired.send().await.unwrap().status().is_client_error(),
        "expired URL reached object storage"
    );
    id
}

/// Exercises the standalone multipart lifecycle over authenticated file RPCs.
#[cfg(feature = "gateway-bin")]
async fn verify_multipart(
    messages: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    actor: &AuthSessionScope,
    file_server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    uploader: &AuthSessionScope,
    peer_server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    peer: &AuthSessionScope,
) -> Uuid {
    use im_protocol::protocol::{
        FileDownloadRequest, FileDownloadResponse, FileMultipartAbortRequest,
        FileMultipartCompleteRequest, FileMultipartCompleteResponse, FileMultipartInitRequest,
        FileMultipartInitResponse, FileMultipartUploadPartRequest, FileMultipartUploadPartResponse,
    };
    use sha2::{Digest, Sha256};
    let bytes: Vec<_> = (0..524_297)
        .map(|position| (position % 251) as u8)
        .collect();
    let conversation = private_conversation(actor);
    let request = FileMultipartInitRequest {
        bucket: "private".into(),
        filename: "multipart.bin".into(),
        size: bytes.len() as i64,
        client_file_id: Uuid::new_v4().to_string(),
        conversation: Some(conversation.clone()),
        sha256: Some(Sha256::digest(&bytes).to_vec()),
        md5: Some(format!("{:x}", md5::compute(&bytes))),
        ..Default::default()
    };
    let init = |nonce, request: &FileMultipartInitRequest| {
        invoke_file(
            file_server,
            uploader,
            ApiMethodId::ApiFileMultipartInit,
            nonce,
            request.encode_to_vec(),
        )
    };
    let session = require_response::<FileMultipartInitResponse>(
        init(4720, &request).await,
        "multipart initialization",
    );
    assert_eq!(session.part_size, 262_144);
    assert_eq!(session.total_parts, 3);
    assert_ne!(session.file_id, session.upload_id);
    assert_eq!(
        session,
        require_response(init(4721, &request).await, "multipart initialization retry")
    );
    let mut parts = Vec::new();
    for (i, part_data) in bytes.chunks(session.part_size as usize).enumerate() {
        let part = FileMultipartUploadPartRequest {
            file_id: session.file_id.clone(),
            upload_id: session.upload_id.clone(),
            part_number: i as i32 + 1,
            part_data: part_data.to_vec(),
        };
        let method = ApiMethodId::ApiFileMultipartUploadPart;
        if i == 0 {
            expect_error(
                invoke_file(peer_server, peer, method, 4722, part.encode_to_vec()).await,
                404,
                "ATTACHMENT_NOT_AVAILABLE",
            );
        }
        let receipt = require_response::<FileMultipartUploadPartResponse>(
            invoke_file(
                file_server,
                uploader,
                method,
                4723 + i as i64,
                part.encode_to_vec(),
            )
            .await,
            "upload part",
        );
        if i == 0 {
            assert_eq!(
                receipt,
                require_response(
                    invoke_file(file_server, uploader, method, 4726, part.encode_to_vec()).await,
                    "retry existing part"
                )
            );
            let mut incompatible = part;
            incompatible.part_data[0] ^= 1;
            expect_error(
                invoke_file(
                    file_server,
                    uploader,
                    method,
                    4727,
                    incompatible.encode_to_vec(),
                )
                .await,
                409,
                "ATTACHMENT_PART_CONFLICT",
            );
        }
        parts.push(receipt.part.unwrap());
    }
    let mut complete = FileMultipartCompleteRequest {
        bucket: "private".into(),
        file_id: session.file_id.clone(),
        upload_id: session.upload_id.clone(),
        parts,
    };
    let invalid = FileMultipartCompleteRequest {
        parts: complete.parts[..2].to_vec(),
        ..complete.clone()
    };
    let method = ApiMethodId::ApiFileMultipartComplete;
    expect_error(
        invoke_file(file_server, uploader, method, 4728, invalid.encode_to_vec()).await,
        409,
        "ATTACHMENT_PARTS_INCOMPLETE",
    );
    complete.parts.reverse();
    let receipt = require_response::<FileMultipartCompleteResponse>(
        invoke_file(
            file_server,
            uploader,
            method,
            4729,
            complete.encode_to_vec(),
        )
        .await,
        "multipart completion",
    );
    assert_eq!(receipt.file_id, session.file_id);
    assert_eq!(
        receipt.verified_mime_type.as_deref(),
        Some("application/octet-stream")
    );
    let committed = Uuid::parse_str(&session.file_id).unwrap();
    assert_eq!(staged_chunks(&mut connection(), committed), 0);
    assert_eq!(
        receipt,
        require_response(
            invoke_file(
                file_server,
                uploader,
                method,
                4730,
                complete.encode_to_vec()
            )
            .await,
            "multipart completion retry"
        )
    );
    let mut send = attachment_request(conversation, committed, 14801);
    let Some(message_envelope::Payload::Plain(content)) = send.envelopes[0].payload.as_mut() else {
        unreachable!()
    };
    let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
        unreachable!()
    };
    media.r#type = MediaType::File as i32;
    assert!(
        invoke(
            messages,
            actor,
            ApiMethodId::ApiMessagesSend,
            4731,
            send.encode_to_vec()
        )
        .await
        .success
    );
    let mut assembled = Vec::new();
    for (index, chunk) in bytes.chunks(session.part_size as usize).enumerate() {
        let start = index as i64 * session.part_size as i64;
        let download = FileDownloadRequest {
            file_id: session.file_id.clone(),
            bucket: Some("private".into()),
            range_start: Some(start),
            range_end: Some(start + chunk.len() as i64 - 1),
            ..Default::default()
        };
        let response = require_response::<FileDownloadResponse>(
            invoke_file(
                peer_server,
                peer,
                ApiMethodId::ApiFileDownload,
                4732 + index as i64,
                download.encode_to_vec(),
            )
            .await,
            "authorized multipart range",
        );
        assembled.extend_from_slice(&response.data);
    }
    assert_eq!(assembled, bytes);
    let cancel_request = FileMultipartInitRequest {
        client_file_id: Uuid::new_v4().to_string(),
        ..request.clone()
    };
    let abandoned = require_response::<FileMultipartInitResponse>(
        init(4736, &cancel_request).await,
        "new cancellable session",
    );
    let part = FileMultipartUploadPartRequest {
        file_id: abandoned.file_id.clone(),
        upload_id: abandoned.upload_id.clone(),
        part_number: 1,
        part_data: bytes[..262_144].to_vec(),
    };
    let part_method = ApiMethodId::ApiFileMultipartUploadPart;
    assert!(
        invoke_file(
            file_server,
            uploader,
            part_method,
            4737,
            part.encode_to_vec()
        )
        .await
        .success
    );
    let abort = FileMultipartAbortRequest {
        file_id: abandoned.file_id,
        upload_id: abandoned.upload_id,
        bucket: "private".into(),
    };
    let cancelled = Uuid::parse_str(&abort.file_id).unwrap();
    assert_eq!(staged_chunks(&mut connection(), cancelled), 1);
    for nonce in [4738, 4739] {
        assert!(
            invoke_file(
                file_server,
                uploader,
                ApiMethodId::ApiFileMultipartAbort,
                nonce,
                abort.encode_to_vec()
            )
            .await
            .success
        );
    }
    expect_error(
        invoke_file(
            file_server,
            uploader,
            part_method,
            4740,
            part.encode_to_vec(),
        )
        .await,
        409,
        "ATTACHMENT_UPLOAD_ABORTED",
    );
    assert_eq!(staged_chunks(&mut connection(), cancelled), 0);

    let bad_digest = FileMultipartInitRequest {
        size: 1,
        sha256: Some(vec![0; 32]),
        md5: None,
        client_file_id: Uuid::new_v4().to_string(),
        ..request
    };
    let stalled = require_response::<FileMultipartInitResponse>(
        init(4741, &bad_digest).await,
        "checksum failure fixture",
    );
    let data = FileMultipartUploadPartRequest {
        file_id: stalled.file_id.clone(),
        upload_id: stalled.upload_id.clone(),
        part_number: 1,
        part_data: vec![8],
    };
    let receipt = require_response::<FileMultipartUploadPartResponse>(
        invoke_file(
            file_server,
            uploader,
            part_method,
            4742,
            data.encode_to_vec(),
        )
        .await,
        "checksum failure chunk",
    );
    let complete = FileMultipartCompleteRequest {
        bucket: "private".into(),
        file_id: stalled.file_id.clone(),
        upload_id: stalled.upload_id,
        parts: vec![receipt.part.unwrap()],
    };
    expect_error(
        invoke_file(
            file_server,
            uploader,
            method,
            4743,
            complete.encode_to_vec(),
        )
        .await,
        422,
        "ATTACHMENT_DIGEST_MISMATCH",
    );
    println!("committed multipart attachment ID: {}", session.file_id);
    Uuid::parse_str(&stalled.file_id).unwrap()
}

/// Counts allocated staging chunks independently of the file protocol response.
#[cfg(feature = "gateway-bin")]
fn staged_chunks(conn: &mut diesel::PgConnection, id: Uuid) -> i64 {
    diesel::sql_query(
        "SELECT count(*) AS value FROM ab_im.im_attachment_parts WHERE attachment_id=$1 AND part_data IS NOT NULL",
    )
    .bind::<SqlUuid, _>(id)
    .get_result::<Scalar>(conn)
    .unwrap().value
}

/// Requires a successful application response and decodes its result payload.
#[cfg(feature = "gateway-bin")]
fn require_response<T: Message + Default>(
    result: im_protocol::protocol::ApiResponse,
    operation: &str,
) -> T {
    let Some(api_response::Result::Data(bytes)) = result.result else {
        panic!("{operation} must succeed: {result:?}");
    };
    T::decode(bytes.as_slice()).unwrap()
}

/// Uploads a fresh fixture through the real file dispatcher and extracts its successful receipt.
#[cfg(feature = "gateway-bin")]
async fn upload_fixture(
    server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    scope: &AuthSessionScope,
    nonce: i64,
    request: &im_protocol::protocol::FileUploadRequest,
) -> im_protocol::protocol::FileUploadResponse {
    let response = invoke_file(
        server,
        scope,
        ApiMethodId::ApiFileUpload,
        nonce,
        request.encode_to_vec(),
    )
    .await;
    let Some(api_response::Result::Data(data)) = response.result else {
        panic!("fixture upload must succeed: {response:?}");
    };
    im_protocol::protocol::FileUploadResponse::decode(data.as_slice()).unwrap()
}

/// Dispatches a canonical file RPC over the separately authenticated without-updates connection.
#[cfg(feature = "gateway-bin")]
async fn invoke_file(
    server: &im_protocol::server::MessageServer<im_protocol::server::InMemoryServerStorage>,
    actor: &AuthSessionScope,
    method: ApiMethodId,
    request_id: i64,
    params: Vec<u8>,
) -> im_protocol::protocol::ApiResponse {
    use im_protocol::protocol::{ApiInvokeModeValue, ApiRequest};
    server
        .dispatch_api_request(
            ApiRequest {
                request_id,
                app_id: actor.app_id,
                method_id: method as i32,
                params,
                invoke_mode: ApiInvokeModeValue::ApiInvokeModeWithoutUpdates as i32,
                ..Default::default()
            },
            actor.device_id,
            actor.protocol_session_id,
            super::LINK.into(),
        )
        .await
        .unwrap()
}

/// An unavailable object cannot consume a conversation position or generate a push.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_reject_an_unconfirmed_attachment_without_committing_a_message() {
    // Given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(
            super::AlreadyBoundAuthority,
        ))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| panic!("an unconfirmed attachment must not publish"),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            4600,
            Vec::new()
        )
        .await
        .success
    );
    let conversation = private_conversation(&actor);
    let target = dm_conversation_id(conversation.user_lo, conversation.user_hi);
    let pending = Uuid::new_v4();
    let expired = Uuid::new_v4();
    let other_conversation = Uuid::new_v4();
    let other_uploader = Uuid::new_v4();
    stage_verified_object(&mut pool.get().unwrap(), &actor, &target, pending);
    stage_verified_object(&mut pool.get().unwrap(), &actor, &target, expired);
    stage_verified_object(
        &mut pool.get().unwrap(),
        &actor,
        &dm_conversation_id(actor.user_id, actor.user_id + 2),
        other_conversation,
    );
    let peer = AuthSessionScope {
        user_id: actor.user_id + 1,
        ..actor.clone()
    };
    stage_verified_object(&mut pool.get().unwrap(), &peer, &target, other_uploader);
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects SET verified_at=NULL,sha256=NULL WHERE id=$1",
    )
    .bind::<SqlUuid, _>(pending)
    .execute(&mut connection())
    .unwrap();
    expire_staged_object(&mut connection(), expired);

    // When / Then
    for (index, file) in [
        Uuid::new_v4(),
        pending,
        expired,
        other_conversation,
        other_uploader,
    ]
    .into_iter()
    .enumerate()
    {
        let response = invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesSend,
            4601 + index as i64,
            attachment_request(conversation.clone(), file, 14601 + index as i64).encode_to_vec(),
        )
        .await;
        expect_error(response, 404, "ATTACHMENT_NOT_AVAILABLE");
    }
    let count: Scalar = diesel::sql_query(
        "SELECT count(*) AS value FROM ab_im.im_messages WHERE app_id=$1 AND random_id BETWEEN $2 AND $3",
    )
    .bind::<BigInt, _>(actor.app_id)
    .bind::<BigInt, _>(14601)
    .bind::<BigInt, _>(14605)
    .get_result(&mut connection())
    .unwrap();
    assert_eq!(count.value, 0);
}

#[derive(QueryableByName)]
struct AttachmentMessage {
    #[diesel(sql_type = Nullable<SqlUuid>)]
    attachment_id: Option<Uuid>,
    #[diesel(sql_type = Binary)]
    envelope: Vec<u8>,
}

/// Persists one canonical reference with verified metadata and replays the original send receipt.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_commit_verified_attachment_metadata_and_replay_the_same_message() {
    // Given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let conversation = private_conversation(&actor);
    let conversation_id = dm_conversation_id(conversation.user_lo, conversation.user_hi);
    let id = Uuid::new_v4();
    let random_id = 14611;
    stage_verified_object(&mut pool.get().unwrap(), &actor, &conversation_id, id);
    let updates = Arc::new(Mutex::new(Vec::new()));
    let published = updates.clone();
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(
            super::AlreadyBoundAuthority,
        ))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool,
        UpdatesConfig::default(),
        |_| Ok(()),
        move |event| {
            if let Some(uk_update::Kind::UpdateMessage(update)) = &event.update.kind {
                published
                    .lock()
                    .unwrap()
                    .push(update.message.as_ref().unwrap().envelope.clone().unwrap());
            }
            Ok(())
        },
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            4610,
            Vec::new()
        )
        .await
        .success
    );
    let mut request = attachment_request(conversation, id, random_id);
    let Some(message_envelope::Payload::Plain(content)) = request.envelopes[0].payload.as_mut()
    else {
        panic!("fixture must send a PLAIN message");
    };
    let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
        panic!("fixture must send media");
    };
    let file = media.file.as_mut().unwrap();
    file.mime_type = "text/html".into();
    file.size = 1;
    media.attributes = Some(MediaAttributes {
        file_name: "client.html".into(),
        ..Default::default()
    });
    let payload = request.encode_to_vec();

    // When
    let response = invoke(
        &server,
        &actor,
        ApiMethodId::ApiMessagesSend,
        4611,
        payload.clone(),
    )
    .await;

    // Then
    assert!(response.success, "{response:?}");
    let Some(api_response::Result::Data(bytes)) = response.result else {
        panic!("send receipt required");
    };
    let first = MessagesSendResponse::decode(bytes.as_slice())
        .unwrap()
        .results
        .remove(0);
    assert!(!first.duplicate);
    let stored: AttachmentMessage = diesel::sql_query(
        "SELECT attachment_id,envelope FROM ab_im.im_messages
         WHERE tenant_id=$1 AND app_id=$2 AND conversation_id=$3 AND random_id=$4",
    )
    .bind::<SqlUuid, _>(actor.tenant_id)
    .bind::<BigInt, _>(actor.app_id)
    .bind::<Text, _>(&conversation_id)
    .bind::<BigInt, _>(random_id)
    .get_result(&mut connection())
    .unwrap();
    assert_eq!(stored.attachment_id, Some(id));
    let canonical = MessageEnvelope::decode(stored.envelope.as_slice()).unwrap();
    let Some(message_envelope::Payload::Plain(content)) = &canonical.payload else {
        panic!("stored PLAIN content required");
    };
    let Some(message_content::Kind::Media(media)) = &content.kind else {
        panic!("stored media required");
    };
    let file = media.file.as_ref().unwrap();
    assert_eq!(file.file_id, id.to_string());
    assert_eq!((file.size, file.mime_type.as_str()), (12, "image/png"));
    assert_eq!(media.attributes.as_ref().unwrap().file_name, "verified.png");
    assert_eq!(*updates.lock().unwrap(), vec![canonical.clone(), canonical]);
    let recipient = AuthSessionScope {
        user_id: actor.user_id + 1,
        ..actor.clone()
    };
    let unrelated = AuthSessionScope {
        user_id: actor.user_id + 2,
        ..actor.clone()
    };
    let mut observer = connection();
    expire_staged_object(&mut observer, id);
    diesel::connection::SimpleConnection::batch_execute(&mut observer, "SET ROLE ab_im_app")
        .unwrap();
    assert!(read_attachment(&mut observer, &recipient, id)
        .unwrap()
        .is_some());
    assert!(read_attachment(&mut observer, &unrelated, id)
        .unwrap()
        .is_none());
    let replay = invoke(&server, &actor, ApiMethodId::ApiMessagesSend, 4612, payload).await;
    let Some(api_response::Result::Data(bytes)) = replay.result else {
        panic!("original send receipt required");
    };
    let again = MessagesSendResponse::decode(bytes.as_slice())
        .unwrap()
        .results
        .remove(0);
    assert_eq!(
        (again.key, again.pts, again.date_ms, again.duplicate),
        (first.key, first.pts, first.date_ms, true)
    );
    assert_eq!(updates.lock().unwrap().len(), 2);
}

/// Attachment visibility follows the committed group message and its recipient's membership windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_resolve_committed_group_attachments_only_inside_current_visible_membership() {
    use mp_im::groups::{create_group_with_state, invite_group_member, remove_group_member};

    // Given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let carol = AuthSessionScope {
        user_id: actor.user_id + 2,
        ..actor.clone()
    };
    let other_host = AuthSessionScope {
        app_id: actor.app_id + 1,
        user_id: actor.user_id + 3,
        ..actor.clone()
    };
    let other_tenant = AuthSessionScope {
        tenant_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
        app_id: 903,
        user_id: actor.user_id + 4,
        ..actor.clone()
    };
    let group = create_group_with_state(
        &mut pool.get().unwrap(),
        &actor,
        "附件区间合同",
        &[actor.user_id + 1, carol.user_id],
    )
    .unwrap()
    .group
    .id;
    let conversation = ConversationRef {
        kind: ConversationKind::Chat as i32,
        id: group,
        ..Default::default()
    };
    let target = format!("chat:{group}");
    let first = Uuid::new_v4();
    let during_gap = Uuid::new_v4();
    let unattached = Uuid::new_v4();
    for id in [first, during_gap, unattached] {
        stage_verified_object(&mut pool.get().unwrap(), &actor, &target, id);
    }
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(
            super::AlreadyBoundAuthority,
        ))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| Ok(()),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            4640,
            Vec::new()
        )
        .await
        .success
    );

    // When / Then
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesSend,
            4641,
            attachment_request(conversation.clone(), first, 14641).encode_to_vec()
        )
        .await
        .success
    );
    let read = |scope, file| read_attachment(&mut pool.get().unwrap(), scope, file).unwrap();
    assert_eq!(read(&actor, first).unwrap().sha256, vec![0xa0; 32]);
    let visible =
        read(&carol, first).expect("current member may read the file referenced by a message");
    assert_eq!(
        (
            visible.byte_size,
            visible.mime_type.as_str(),
            visible.original_name.as_str()
        ),
        (12, "image/png", "verified.png")
    );
    assert!(read(&carol, unattached).is_none());
    assert!(read(&other_host, first).is_none());
    assert!(read(&other_tenant, first).is_none());
    remove_group_member(&mut pool.get().unwrap(), &actor, group, carol.user_id).unwrap();
    assert!(read(&carol, first).is_none());
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesSend,
            4642,
            attachment_request(conversation, during_gap, 14642).encode_to_vec()
        )
        .await
        .success
    );
    invite_group_member(&mut pool.get().unwrap(), &actor, group, carol.user_id).unwrap();
    assert!(read(&carol, first).is_some());
    assert!(read(&carol, during_gap).is_none());
}

/// Applies each canonical group media permission even when the attachment itself is confirmed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_enforce_the_individual_group_attachment_restrictions() {
    // Given
    let pool = restricted_pool();
    let (server, actor) = bound_server(pool.clone()).await;
    let group = mp_im::groups::create_group_with_state(
        &mut pool.get().unwrap(),
        &actor,
        "附件发送权限",
        &[actor.user_id + 1],
    )
    .unwrap()
    .group
    .id;
    let conversation = ConversationRef {
        kind: ConversationKind::Chat as i32,
        id: group,
        ..Default::default()
    };
    let gateway = Wire2WebSocketGateway::new(
        server,
        Arc::new(Wire2SessionAuth::new(Arc::new(
            super::AlreadyBoundAuthority,
        ))),
        tokio::runtime::Handle::current(),
        Wire2WebSocketConfig::default(),
    )
    .with_postgres_envelope(
        pool.clone(),
        UpdatesConfig::default(),
        |_| Ok(()),
        |_| Ok(()),
    );
    let server = gateway.message_server().read().await;
    assert!(
        invoke(
            &server,
            &actor,
            ApiMethodId::ApiUpdatesGetstate,
            4650,
            Vec::new()
        )
        .await
        .success
    );

    for (index, (kind, bit, mime)) in [
        (MediaType::Photo, 19, "image/png"),
        (MediaType::Video, 20, "video/mp4"),
        (MediaType::Audio, 22, "audio/mpeg"),
        (MediaType::File, 24, "application/pdf"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = Uuid::new_v4();
        stage_verified_object(
            &mut pool.get().unwrap(),
            &actor,
            &format!("chat:{group}"),
            id,
        );
        diesel::sql_query("UPDATE ab_im.im_attachment_objects SET mime_type=$2 WHERE id=$1")
            .bind::<SqlUuid, _>(id)
            .bind::<Text, _>(mime)
            .execute(&mut connection())
            .unwrap();
        let mut request = attachment_request(conversation.clone(), id, 14650 + index as i64);
        let Some(message_envelope::Payload::Plain(content)) = request.envelopes[0].payload.as_mut()
        else {
            panic!("fixture must send a PLAIN message");
        };
        let Some(message_content::Kind::Media(media)) = content.kind.as_mut() else {
            panic!("fixture must send media");
        };
        media.r#type = kind as i32;
        let payload = request.encode_to_vec();
        let mut observer = connection();
        let set_rights = |conn: &mut diesel::PgConnection, rights| {
            diesel::sql_query(
                "UPDATE ab_im.chat_participants SET banned_rights=$5
                 WHERE tenant_id=$1 AND app_id=$2 AND chat_id=$3 AND user_id=$4",
            )
            .bind::<SqlUuid, _>(actor.tenant_id)
            .bind::<BigInt, _>(actor.app_id)
            .bind::<BigInt, _>(group)
            .bind::<BigInt, _>(actor.user_id)
            .bind::<BigInt, _>(rights)
            .execute(conn)
            .unwrap();
        };
        set_rights(&mut observer, 1_i64 << bit);

        // When / Then
        let denied = invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesSend,
            4651 + index as i64 * 2,
            payload.clone(),
        )
        .await;
        expect_error(denied, 403, "GROUP_SEND_FORBIDDEN");
        set_rights(&mut observer, 0);
        let allowed = invoke(
            &server,
            &actor,
            ApiMethodId::ApiMessagesSend,
            4652 + index as i64 * 2,
            payload,
        )
        .await;
        assert!(allowed.success, "{kind:?}: {allowed:?}");
    }
}

/// Models storage confirmation under the same database role used by the gateway.
fn stage_verified_object(
    conn: &mut diesel::PgConnection,
    actor: &AuthSessionScope,
    conversation_id: &str,
    id: Uuid,
) {
    with_envelope_scope(conn, actor, |tx| {
        diesel::sql_query(
            "INSERT INTO ab_im.im_attachment_objects
                (tenant_id,app_id,conversation_id,uploader_user_id,id,byte_size,mime_type,
                 original_name,stage_expires_at,verified_at,sha256)
             VALUES ($1,$2,$3,$4,$5,12,'image/png','verified.png',
                now()+interval '15 minutes',now(),decode(repeat('a0',32),'hex'))",
        )
        .bind::<SqlUuid, _>(actor.tenant_id)
        .bind::<BigInt, _>(actor.app_id)
        .bind::<Text, _>(conversation_id)
        .bind::<BigInt, _>(actor.user_id)
        .bind::<SqlUuid, _>(id)
        .execute(tx)?;
        Ok::<_, EnvelopeStorageError>(())
    })
    .unwrap();
}

/// Simulates time past the staged-object deadline while preserving the verification timestamp order.
fn expire_staged_object(conn: &mut diesel::PgConnection, id: Uuid) {
    diesel::sql_query(
        "UPDATE ab_im.im_attachment_objects
         SET created_at=now()-interval '20 minutes',verified_at=now()-interval '19 minutes',
             stage_expires_at=now()-interval '1 minute'
         WHERE id=$1",
    )
    .bind::<SqlUuid, _>(id)
    .execute(conn)
    .unwrap();
}

/// Returns the canonical private target of the two adjacent accounts in the fixture.
fn private_conversation(actor: &AuthSessionScope) -> ConversationRef {
    ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: actor.user_id,
        user_hi: actor.user_id + 1,
        ..Default::default()
    }
}

/// Uses a private media FileRef in the existing PLAIN envelope, with file attributes set by storage.
fn attachment_request(
    conversation: ConversationRef,
    file: Uuid,
    random_id: i64,
) -> MessagesSendRequest {
    MessagesSendRequest {
        envelopes: vec![MessageEnvelope {
            version: 1,
            random_id,
            conversation: Some(conversation),
            payload: Some(message_envelope::Payload::Plain(MessageContent {
                kind: Some(message_content::Kind::Media(MediaContent {
                    r#type: MediaType::Photo as i32,
                    file: Some(FileRef {
                        file_id: file.to_string(),
                        ..Default::default()
                    }),
                    ..Default::default()
                })),
                ..Default::default()
            })),
            ..Default::default()
        }],
        ..Default::default()
    }
}
