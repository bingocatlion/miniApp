//! In-memory presigned URLs for a durable multipart session.

use super::*;
use web_sys::{ReferrerPolicy, RequestCredentials, RequestRedirect};

#[derive(Deserialize)]
struct RefreshedParts {
    file_id: String,
    upload_id: String,
    part_urls: Vec<PresignedPartUrl>,
}

/// URLs for the remaining parts of one upload attempt.
pub(super) struct PartUrls(HashMap<i32, PresignedPartUrl>);

impl PartUrls {
    /// Loads the initial URLs or refreshes only unacknowledged parts after reopening.
    pub(super) async fn for_session(
        attempt: &UploadAttempt<'_>,
        session: &MultipartTransferSession,
        initial: Option<Vec<PresignedPartUrl>>,
    ) -> Result<Self, JsValue> {
        let missing = session
            .parts
            .iter()
            .filter(|part| part.status != MultipartPartStatus::Completed)
            .map(|part| part.part_number)
            .collect::<Vec<_>>();
        let mut urls = Self(HashMap::with_capacity(missing.len()));
        if let Some(initial) = initial {
            urls.insert(&missing, initial)?;
        } else if !missing.is_empty() {
            urls.refresh(attempt, session, &missing).await?;
        }
        Ok(urls)
    }

    /// Uploads one part, renewing a stale URL or one rejected by the object store.
    pub(super) async fn put(
        &mut self,
        attempt: &UploadAttempt<'_>,
        session: &MultipartTransferSession,
        number: i32,
        bytes: &[u8],
    ) -> Result<String, JsValue> {
        if self.current_url(number).is_none() {
            self.refresh(attempt, session, &[number]).await?;
        }
        let mut response = self.send(attempt, number, bytes).await?;
        if matches!(response.status(), 401 | 403) {
            self.refresh(attempt, session, &[number]).await?;
            response = self.send(attempt, number, bytes).await?;
        }
        if !response.ok() {
            return Err(file_error(format!(
                "signed upload part {number} returned HTTP {}",
                response.status()
            )));
        }
        let etag = response
            .headers()
            .get("ETag")?
            .map(|value| value.trim().trim_matches('"').to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| file_error("object storage did not expose a part ETag"))?;
        self.0.remove(&number);
        Ok(etag)
    }

    /// Requests new URLs for the unchanged file, session and explicit part numbers.
    async fn refresh(
        &mut self,
        attempt: &UploadAttempt<'_>,
        session: &MultipartTransferSession,
        parts: &[i32],
    ) -> Result<(), JsValue> {
        let renewed: RefreshedParts = attempt
            .post_json(
                "presigned/multipart/refresh",
                &serde_json::json!({
                    "bucket": session.bucket,
                    "file_id": session.file_id,
                    "upload_id": session.upload_id,
                    "part_numbers": parts,
                }),
            )
            .await?;
        if renewed.file_id != session.file_id || renewed.upload_id != session.upload_id {
            return Err(file_error(
                "signed part refresh returned a different upload session",
            ));
        }
        self.insert(parts, renewed.part_urls)?;
        tracing::debug!(parts = parts.len(), "refreshed signed Web upload URLs");
        Ok(())
    }

    /// Checks that the server supplied exactly one URL for each requested part.
    fn insert(&mut self, expected: &[i32], urls: Vec<PresignedPartUrl>) -> Result<(), JsValue> {
        let mut parts: HashSet<i32> = expected.iter().copied().collect();
        for url in urls {
            if !parts.remove(&url.part_number) {
                return Err(file_error("signed upload returned an unexpected part URL"));
            }
            self.0.insert(url.part_number, url);
        }
        if !parts.is_empty() {
            return Err(file_error(
                "signed upload did not return all requested part URLs",
            ));
        }
        Ok(())
    }

    /// Rechecks the URL clock after every previous part and request.
    fn current_url(&self, number: i32) -> Option<&str> {
        self.0
            .get(&number)
            .filter(|part| part.expires_at > (js_sys::Date::now() / 1000.0) as i64)
            .map(|part| part.upload_url.as_str())
    }

    /// Sends raw part bytes without ambient page credentials or a referrer.
    async fn send(
        &self,
        attempt: &UploadAttempt<'_>,
        number: i32,
        bytes: &[u8],
    ) -> Result<Response, JsValue> {
        let signed = self
            .current_url(number)
            .ok_or_else(|| file_error("refreshed signed upload URL already expired"))?;
        let url = Url::new(signed).map_err(|_| file_error("invalid signed upload URL"))?;
        if !matches!(url.protocol().as_str(), "https:" | "http:")
            || !url.username().is_empty()
            || !url.password().is_empty()
            || !url.hash().is_empty()
        {
            return Err(file_error("invalid signed upload URL"));
        }
        let init = RequestInit::new();
        init.set_method("PUT");
        init.set_credentials(RequestCredentials::Omit);
        init.set_referrer_policy(ReferrerPolicy::NoReferrer);
        init.set_redirect(RequestRedirect::Error);
        init.set_body(bytes_to_uint8_array(bytes).as_ref());
        fetch_with_abort(attempt.task_id, attempt.attempt_id, signed, &init)
            .await
            .map_err(|error| {
                if serde_wasm_bindgen::from_value::<SdkError>(error)
                    .is_ok_and(|error| error.kind() == "OperationCancelled")
                {
                    js_abort_error(attempt.task_id)
                } else {
                    to_js_error("NetworkError", "signed part PUT failed")
                }
            })
    }
}
