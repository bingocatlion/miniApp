//! Persists the identities and receipts needed to replay interrupted Open uploads.

use bytes::Bytes;
use mp_contract::{OpenFilesCompleteRequest, OpenFilesPresignRequest, OpenFilesPresignResponse};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    authorization, complete_file_ref, encode, file_request, invalid_plan, part_bytes, part_receipt,
    signed_part_url, OpenFileClient, OPEN_PREFIX,
};
use crate::{SdkError, SdkResult};
use mp_contract::{MethodSpec, OpenFilesPresign};

/// Serializable state for a single upload. Keep it in an account-scoped task store.
///
/// Start each task with a default checkpoint. Reuse it with the same OAuth subject and
/// exact source on subsequent attempts. The checkpoint holds no bearer or signed URLs.
#[derive(Default, Serialize, Deserialize)]
pub struct OpenFileUploadCheckpoint {
    intent: Option<UploadIntent>,
    session: Option<UploadSession>,
}

#[derive(Serialize, Deserialize)]
struct UploadIntent {
    issuer: String,
    application: Option<String>,
    request: OpenFilesPresignRequest,
    presign_id: Uuid,
    complete_id: Uuid,
}

#[derive(Serialize, Deserialize)]
struct UploadSession {
    reference: String,
    complete_url: String,
    etags: Vec<Option<String>>,
}

struct UploadSource<'a> {
    filename: &'a str,
    content_type: &'a str,
    bytes: Bytes,
    application: Option<String>,
}

struct UploadPlan {
    session: UploadSession,
    pending: Vec<(usize, Url)>,
}

#[derive(Deserialize)]
struct CompletionReceipt {
    file_ref: String,
}

#[cfg(feature = "updates")]
impl crate::app_session::AppSession {
    /// Uploads using a caller-owned checkpoint and the bound application's file.write grant.
    ///
    /// A later launch can resume the task for the same application, device and account.
    /// The callback must commit each snapshot before returning.
    pub async fn upload_file_checkpointed(
        &self,
        filename: &str,
        content_type: &str,
        data: Bytes,
        checkpoint: &mut OpenFileUploadCheckpoint,
        save: impl AsyncFnMut(&OpenFileUploadCheckpoint) -> SdkResult<()>,
    ) -> SdkResult<String> {
        let (sdk, scope) = self.open_upload_scope()?;
        let lifetime = self.lifetime(&sdk)?;
        let client = OpenFileClient::new(sdk.auth_issuer().as_str())?;
        let operation = client.resume_with(
            UploadSource {
                filename,
                content_type,
                bytes: data,
                application: Some(scope),
            },
            checkpoint,
            save,
            #[cfg(not(target_arch = "wasm32"))]
            sdk.runtime(),
            async |path, request_id, body| self.post_open_file(path, request_id, body).await,
        );
        tokio::select! {
            biased;
            () = lifetime.ended() => lifetime.check().and(Err(SdkError::not_initialized())),
            result = operation => result,
        }
    }

    /// Derives the durable queue and checkpoint scope from current application authority.
    pub(super) fn open_upload_scope(&self) -> SdkResult<(std::sync::Arc<crate::MpSdk>, String)> {
        let sdk = self.require_capability("file")?;
        let (_, user) = self.oauth_context(&["file.write".into()])?;
        let device = sdk.device_sessions()?.metadata();
        let mut scope = Sha256::new();
        for value in [
            sdk.base_url().as_str(),
            self.namespace().app_id(),
            &device.public_key,
            &user,
        ] {
            scope.update((value.len() as u64).to_be_bytes());
            scope.update(value.as_bytes());
        }
        Ok((sdk, hex::encode(scope.finalize())))
    }
}

impl OpenFileClient {
    /// Uploads bytes and saves each recoverable step through the caller's storage callback.
    ///
    /// The callback must commit each snapshot before returning. Reopen the last committed
    /// checkpoint with the original bytes after cancellation, network failure or restart.
    /// Use one attempt per task at a time and keep checkpoints scoped to the bearer subject.
    pub async fn upload_checkpointed(
        &self,
        bearer: &str,
        filename: &str,
        content_type: &str,
        data: Bytes,
        checkpoint: &mut OpenFileUploadCheckpoint,
        save: impl AsyncFnMut(&OpenFileUploadCheckpoint) -> SdkResult<()>,
    ) -> SdkResult<String> {
        let authorization = authorization(bearer)?;
        #[cfg(not(target_arch = "wasm32"))]
        let runtime = super::current_runtime()?;
        self.resume_with(
            UploadSource {
                filename,
                content_type,
                bytes: data,
                application: None,
            },
            checkpoint,
            save,
            #[cfg(not(target_arch = "wasm32"))]
            &runtime,
            async |path, request_id, body| {
                self.authorized_post(
                    &authorization,
                    path,
                    request_id,
                    body,
                    #[cfg(not(target_arch = "wasm32"))]
                    &runtime,
                )
                .await
            },
        )
        .await
    }

    /// Drives the same persisted state transitions for either platform auth transport.
    async fn resume_with(
        &self,
        source: UploadSource<'_>,
        checkpoint: &mut OpenFileUploadCheckpoint,
        mut save: impl AsyncFnMut(&OpenFileUploadCheckpoint) -> SdkResult<()>,
        #[cfg(not(target_arch = "wasm32"))] runtime: &tokio::runtime::Handle,
        mut post: impl AsyncFnMut(&str, &str, Zeroizing<Vec<u8>>) -> SdkResult<Option<Box<RawValue>>>,
    ) -> SdkResult<String> {
        let (mut request, count) =
            file_request(source.filename, source.content_type, source.bytes.len())?;
        request.sha256 = Some(
            source_digest(
                &source.bytes,
                #[cfg(not(target_arch = "wasm32"))]
                runtime,
            )
            .await?,
        );
        let recovering = checkpoint.intent.is_some();
        let (presign_id, complete_id) = checkpoint.prepare(
            self.issuer.url().as_str(),
            source.application,
            &request,
            count,
        )?;
        save(checkpoint).await?;
        let route = format!("{OPEN_PREFIX}{}", OpenFilesPresign::PATH);
        let mut pending = None;
        if checkpoint.session.is_none() {
            let plan = UploadPlan::decode(
                post(&route, &presign_id.to_string(), encode(&request)?).await?,
                count,
            )?;
            if plan.pending.len() != count {
                return Err(invalid_plan());
            }
            checkpoint.session = Some(plan.session);
            save(checkpoint).await?;
            // A replay of the first POST may contain links from before the interruption.
            if !recovering {
                pending = Some(plan.pending);
            }
        }

        if checkpoint.session()?.etags.iter().any(Option::is_none) {
            let parts = match pending {
                Some(parts) => parts,
                None => {
                    let session = checkpoint.session()?;
                    request.upload_session_ref = Some(session.reference.clone());
                    let plan = UploadPlan::decode(
                        post(&route, &Uuid::now_v7().to_string(), encode(&request)?).await?,
                        count,
                    )?;
                    if plan.session.reference != session.reference
                        || plan.session.complete_url != session.complete_url
                    {
                        return Err(invalid_plan());
                    }
                    checkpoint.session = Some(plan.session);
                    save(checkpoint).await?;
                    plan.pending
                }
            };
            for (index, url) in parts {
                let receipt = self
                    .put_part(
                        url,
                        part_bytes(&source.bytes, index),
                        #[cfg(not(target_arch = "wasm32"))]
                        runtime,
                    )
                    .await?;
                checkpoint.session.as_mut().ok_or_else(invalid_plan)?.etags[index] = Some(receipt);
                save(checkpoint).await?;
            }
        }

        let session = checkpoint.session()?;
        let etags = session
            .etags
            .iter()
            .cloned()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(invalid_plan)?;
        let completed = post(
            &session.complete_url,
            &complete_id.to_string(),
            encode(&OpenFilesCompleteRequest { etags })?,
        )
        .await?;
        let receipt: CompletionReceipt =
            serde_json::from_str(completed.ok_or_else(invalid_plan)?.get())
                .map_err(|_| invalid_plan())?;
        if receipt.file_ref != complete_file_ref(&session.complete_url)? {
            return Err(invalid_plan());
        }
        tracing::debug!(
            parts = count,
            resumed = recovering,
            "completed checkpointed Open API file upload"
        );
        Ok(receipt.file_ref)
    }
}

impl OpenFileUploadCheckpoint {
    /// Reports bytes covered by saved receipts for the upload task snapshot.
    #[cfg(feature = "updates")]
    pub(super) fn transferred_bytes(&self) -> u64 {
        let (Some(intent), Some(session)) = (&self.intent, &self.session) else {
            return 0;
        };
        let total = intent.request.size.max(0) as u64;
        let part_size = super::PART_SIZE as u64;
        session
            .etags
            .iter()
            .enumerate()
            .filter(|(_, etag)| etag.is_some())
            .map(|(index, _)| {
                total
                    .saturating_sub(index as u64 * part_size)
                    .min(part_size)
            })
            .sum()
    }

    /// Checks checkpoint ownership and source, or assigns the IDs for a new task.
    fn prepare(
        &mut self,
        issuer: &str,
        application: Option<String>,
        request: &OpenFilesPresignRequest,
        count: usize,
    ) -> SdkResult<(Uuid, Uuid)> {
        if let Some(intent) = &self.intent {
            if intent.issuer != issuer
                || intent.application != application
                || &intent.request != request
            {
                return Err(SdkError::invalid_input(
                    "Open API upload checkpoint source changed",
                ));
            }
            if intent.presign_id.get_version_num() != 7
                || intent.complete_id.get_version_num() != 7
                || intent.presign_id == intent.complete_id
            {
                return Err(invalid_plan());
            }
            if let Some(session) = &self.session {
                session.validate(count)?;
            }
            return Ok((intent.presign_id, intent.complete_id));
        }
        if self.session.is_some() {
            return Err(invalid_plan());
        }
        let presign_id = Uuid::now_v7();
        let complete_id = Uuid::now_v7();
        self.intent = Some(UploadIntent {
            issuer: issuer.to_owned(),
            application,
            request: request.clone(),
            presign_id,
            complete_id,
        });
        Ok((presign_id, complete_id))
    }

    /// Retrieves the saved server identity once the allocation has been acknowledged.
    fn session(&self) -> SdkResult<&UploadSession> {
        self.session.as_ref().ok_or_else(invalid_plan)
    }
}

impl UploadSession {
    /// Checks persisted identities and receipt shape before issuing any request.
    fn validate(&self, count: usize) -> SdkResult<()> {
        complete_file_ref(&self.complete_url)?;
        let canonical = Uuid::parse_str(&self.reference)
            .ok()
            .is_some_and(|id| id.to_string() == self.reference);
        if !canonical || self.etags.len() != count {
            return Err(invalid_plan());
        }
        for etag in self.etags.iter().flatten() {
            part_receipt(Some(etag))?;
        }
        Ok(())
    }
}

impl UploadPlan {
    /// Requires each planned part to appear exactly once as a PUT or a storage receipt.
    fn decode(data: Option<Box<RawValue>>, count: usize) -> SdkResult<Self> {
        let reply: OpenFilesPresignResponse =
            serde_json::from_str(data.ok_or_else(invalid_plan)?.get())
                .map_err(|_| invalid_plan())?;
        let mut present = vec![false; count];
        let mut session = UploadSession {
            reference: reply.upload_session_ref,
            complete_url: reply.complete_url,
            etags: vec![None; count],
        };
        session.validate(count)?;
        let mut pending = Vec::new();
        for part in reply.parts {
            let index = claim_part(&mut present, part.n)?;
            pending.push((index, signed_part_url(&part.url)?));
        }
        for receipt in reply.uploaded_parts.into_iter().flatten() {
            let index = claim_part(&mut present, receipt.n)?;
            session.etags[index] = Some(part_receipt(Some(&receipt.etag))?);
        }
        if present.iter().any(|seen| !seen) {
            return Err(invalid_plan());
        }
        pending.sort_unstable_by_key(|(index, _)| *index);
        Ok(Self { session, pending })
    }
}

/// Returns a zero-based part index and rejects duplicates across both response fields.
fn claim_part(present: &mut [bool], part: i64) -> SdkResult<usize> {
    let index = usize::try_from(part)
        .ok()
        .and_then(|number| number.checked_sub(1))
        .filter(|index| *index < present.len())
        .ok_or_else(invalid_plan)?;
    if std::mem::replace(&mut present[index], true) {
        return Err(invalid_plan());
    }
    Ok(index)
}

/// Hashes native file data outside the async HTTP executor.
#[cfg(not(target_arch = "wasm32"))]
async fn source_digest(data: &Bytes, runtime: &tokio::runtime::Handle) -> SdkResult<String> {
    let data = data.clone();
    runtime
        .spawn_blocking(move || hex::encode(Sha256::digest(&data)))
        .await
        .map_err(|_| SdkError::file_operation("could not hash upload source"))
}

/// Hashes browser file data while yielding between parts so cancellation can run.
#[cfg(target_arch = "wasm32")]
async fn source_digest(data: &Bytes) -> SdkResult<String> {
    let mut digest = Sha256::new();
    for (index, part) in data.chunks(super::PART_SIZE).enumerate() {
        if index > 0 {
            crate::time::sleep(std::time::Duration::ZERO).await;
        }
        digest.update(part);
    }
    Ok(hex::encode(digest.finalize()))
}
