//! Host signing primitives for the real distribution search fixtures.

use diesel::{
    sql_query,
    sql_types::{Binary, Text, Uuid as SqlUuid},
    PgConnection, RunQueryDsl,
};
use mp_kernel::host_key::{derive_sign_key, GeneratedHostKey};
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
use mp_server::security::host_signature::{sign, HostSignatureRequest};
use mp_server::security::kms::{KmsEnvelope, LocalKmsEnvelope};
use uuid::Uuid;

/// Creates an isolated signing credential under the configured envelope reference.
pub async fn seed_host_key(
    owner: &mut PgConnection,
    kms: &LocalKmsEnvelope,
    host: Uuid,
    wrap_ref: &str,
) -> (GeneratedHostKey, zeroize::Zeroizing<[u8; 32]>) {
    let credential = GeneratedHostKey::generate().unwrap();
    let signing_key = derive_sign_key(&credential.host_key, &credential.secret);
    let wrapped = kms.wrap(wrap_ref, signing_key.as_slice()).await.unwrap();
    sql_query("INSERT INTO mp_identity.host_app_key (host_app_id,host_key,secret_hash,sign_key_enc) VALUES ($1,$2,'fixture',$3)")
        .bind::<SqlUuid, _>(host)
        .bind::<Text, _>(&credential.host_key)
        .bind::<Binary, _>(&wrapped)
        .execute(owner).unwrap();
    (credential, signing_key)
}

/// Signs a real distribution query so the contract exercises the normal query-signature path.
#[cfg(all(
    feature = "miniapp-distribution",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
pub fn search_url_for(
    origin: &str,
    key: &str,
    signing_key: &[u8; 32],
    params: &[(&str, &str)],
) -> reqwest::Url {
    let path = "/v1/dist/search";
    let mut url = reqwest::Url::parse(&format!("{origin}{path}")).unwrap();
    let timestamp = chrono::Utc::now().timestamp().to_string();
    url.query_pairs_mut()
        .append_pair("host", key)
        .append_pair("ts", &timestamp)
        .extend_pairs(params);
    let signature = sign(
        signing_key,
        &HostSignatureRequest {
            method: "GET",
            path,
            query: url.query().unwrap(),
            timestamp: &timestamp,
            body: b"",
        },
    )
    .unwrap();
    url.query_pairs_mut().append_pair("sign", &signature);
    url
}
