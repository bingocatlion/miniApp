//! S3 multipart lifecycle restricted to a server-owned attachment staging key.

use super::{ObjectKey, S3Store, STAGING_PREFIX};
use crate::protocol::attachment_file::{error, storage_unavailable};
use im_protocol::{protocol::FilePartInfo, ProtocolResult};
use reqwest::{blocking::Response, Method, StatusCode, Url};
use serde::{de::DeserializeOwned, Deserialize};
use std::{
    collections::HashMap,
    io::Read,
    time::{Duration, SystemTime},
};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InitiatedUpload {
    upload_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ListedUpload {
    key: String,
    upload_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UploadList {
    is_truncated: bool,
    #[serde(rename = "Upload", default)]
    uploads: Vec<ListedUpload>,
}

#[derive(Deserialize)]
struct CompletedUpload {
    #[serde(rename = "ETag")]
    etag: String,
}

impl S3Store {
    /// Finds the exact staging upload so a lost initiation response can be recovered.
    pub(in super::super) fn begin_multipart(&self, key: ObjectKey) -> ProtocolResult<String> {
        let existing = self.list_staging_uploads(key)?;
        match existing.as_slice() {
            [upload_id] => return Ok(upload_id.clone()),
            [] => (),
            _ => return Err(storage_unavailable()),
        }
        let mut url = self.object_url(STAGING_PREFIX, key)?;
        url.query_pairs_mut().append_pair("uploads", "");
        let result: InitiatedUpload = read_xml(self.send_signed(Method::POST, url, &[], &[])?)?;
        validate_upload_id(result.upload_id)
    }

    /// Restricts a signed PUT to the planned part number and exact byte length.
    pub(in super::super) fn presign_part(
        &self,
        key: ObjectKey,
        upload_id: &str,
        part: i32,
        size: i64,
        signed_at: SystemTime,
        ttl: Duration,
    ) -> ProtocolResult<Url> {
        let mut url = self.multipart_url(key, upload_id)?;
        url.query_pairs_mut()
            .append_pair("partNumber", &part.to_string());
        self.presign_put(
            url,
            &HashMap::from([("content-length".into(), size.to_string())]),
            signed_at,
            ttl,
        )
    }

    /// Finalizes storage using client receipts checked by S3. A missing upload can mean completion already committed.
    pub(in super::super) fn complete_multipart(
        &self,
        key: ObjectKey,
        upload_id: &str,
        parts: &[FilePartInfo],
    ) -> ProtocolResult<()> {
        let mut body = "<CompleteMultipartUpload>".to_owned();
        for part in parts {
            use std::fmt::Write as _;
            let etag = quick_xml::escape::escape(part.etag.trim_matches('"'));
            write!(
                body,
                "<Part><PartNumber>{}</PartNumber><ETag>\"{etag}\"</ETag></Part>",
                part.part_number
            )
            .map_err(|_| storage_unavailable())?;
        }
        body.push_str("</CompleteMultipartUpload>");
        let response = self.send_signed(
            Method::POST,
            self.multipart_url(key, upload_id)?,
            body.as_bytes(),
            &[("content-type", "application/xml")],
        )?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(()),
            StatusCode::BAD_REQUEST => Err(error(409, "ATTACHMENT_PART_CONFLICT")),
            _ => {
                let completed: CompletedUpload = read_xml(response)?;
                if completed.etag.is_empty() {
                    return Err(storage_unavailable());
                }
                Ok(())
            }
        }
    }

    /// Aborts every upload for this exact key, including an unrecorded successful initiation.
    pub(in super::super) fn abort_staging_uploads(&self, key: ObjectKey) -> ProtocolResult<()> {
        for upload_id in self.list_staging_uploads(key)? {
            let response = self.send_signed(
                Method::DELETE,
                self.multipart_url(key, &upload_id)?,
                &[],
                &[],
            )?;
            if !matches!(
                response.status(),
                StatusCode::NO_CONTENT | StatusCode::NOT_FOUND
            ) {
                return Err(storage_unavailable());
            }
        }
        Ok(())
    }

    /// Lists bounded results using the exact namespace key as a server-generated prefix.
    fn list_staging_uploads(&self, key: ObjectKey) -> ProtocolResult<Vec<String>> {
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| storage_unavailable())?
            .push(&self.bucket);
        let object = format!(
            "{STAGING_PREFIX}/{}/{}/{}",
            key.tenant_id, key.app_id, key.id
        );
        url.query_pairs_mut()
            .append_pair("uploads", "")
            .append_pair("prefix", &object)
            .append_pair("max-uploads", "16");
        let result: UploadList = read_xml(self.send_signed(Method::GET, url, &[], &[])?)?;
        if result.is_truncated {
            return Err(storage_unavailable());
        }
        result
            .uploads
            .into_iter()
            .filter(|upload| upload.key == object)
            .map(|upload| validate_upload_id(upload.upload_id))
            .collect()
    }

    /// Keeps the provider handle in the query of the same private staging object.
    fn multipart_url(&self, key: ObjectKey, upload_id: &str) -> ProtocolResult<Url> {
        let mut url = self.object_url(STAGING_PREFIX, key)?;
        url.query_pairs_mut().append_pair("uploadId", upload_id);
        Ok(url)
    }
}

/// Limits provider handles before they are stored or embedded in URLs.
fn validate_upload_id(value: String) -> ProtocolResult<String> {
    if value.is_empty() || value.len() > 2048 || value.chars().any(char::is_control) {
        return Err(storage_unavailable());
    }
    Ok(value)
}

/// Rejects oversized, malformed and error responses without returning provider body text.
fn read_xml<T: DeserializeOwned>(response: Response) -> ProtocolResult<T> {
    if !response.status().is_success() {
        return Err(storage_unavailable());
    }
    let mut body = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| storage_unavailable())?;
    if body.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(storage_unavailable());
    }
    quick_xml::de::from_reader(body.as_slice()).map_err(|_| storage_unavailable())
}
