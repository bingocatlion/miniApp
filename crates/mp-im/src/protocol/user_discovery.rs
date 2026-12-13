//! Public, scoped user discovery for independent IM clients.

use im_protocol::protocol::ContactsSearchRequest;
use im_protocol::protocol::{
    contacts_found, peer, user, ContactsFound, ContactsFoundCtor, ContactsSearchResponse, Peer,
    PeerUserCtor, User,
};
use im_protocol::{ProtocolError, ProtocolResult};
use prost::Message;

/// Validates bounded user discovery input before a database connection is acquired.
fn normalize_search(request: ContactsSearchRequest) -> ProtocolResult<(String, i32)> {
    let q = request.q.trim();
    if !(3..=64).contains(&q.chars().count()) || !(1..=20).contains(&request.limit) {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "INVALID_USER_SEARCH".into(),
        });
    }
    Ok((q.to_owned(), request.limit))
}

/// Encodes only the host's public user projections with exact protocol IDs.
fn encode_contacts_search(app_id: i64, users: Vec<User>) -> Vec<u8> {
    let results = users
        .iter()
        .filter_map(|person| match person.kind.as_ref()? {
            user::Kind::User(person) => Some(Peer {
                kind: Some(peer::Kind::PeerUser(PeerUserCtor {
                    user_id: person.id,
                    app_id: Some(app_id),
                })),
            }),
            user::Kind::UserEmpty(_) => None,
        })
        .collect();
    ContactsSearchResponse {
        result: Some(ContactsFound {
            kind: Some(contacts_found::Kind::ContactsFound(ContactsFoundCtor {
                users,
                results,
                my_results: Vec::new(),
                chats: Vec::new(),
            })),
        }),
    }
    .encode_to_vec()
}

use super::{auth_scope::auth_session_scope_from_context, user_profile::display_user};
use crate::tenancy::run_for_tenant;
use diesel::{
    prelude::*,
    r2d2::{ConnectionManager, Pool},
    sql_types::{BigInt, Integer, Nullable, Text, Uuid as SqlUuid},
};
use im_protocol::{
    protocol::ApiMethodId,
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    RpcContext,
};
use std::time::Duration;

type PgPool = Pool<ConnectionManager<PgConnection>>;

#[derive(QueryableByName)]
struct DiscoveredUser {
    #[diesel(sql_type = BigInt)]
    im_user_id: i64,
    #[diesel(sql_type = Text)]
    username: String,
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
}

/// Serves bounded user discovery using only the authenticated application's public directory.
pub struct PostgresContactsSearchHandler(PgPool);

impl PostgresContactsSearchHandler {
    /// Injects the gateway's restricted pool; no public user table is exposed to that role.
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }
}

impl RpcHandler for PostgresContactsSearchHandler {
    /// Rejects dispatch that cannot preserve the asynchronous database boundary.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "contacts.search requires asynchronous dispatch".into(),
        ))
    }

    /// Marks this query for the registry's bounded asynchronous dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Binds the verified tenant and app to the security-definer public-field projection.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = auth_session_scope_from_context(context)?;
            let request = ContactsSearchRequest::decode(params)
                .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
            let (q, limit) = normalize_search(request)?;
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            let pool = self.0.clone();
            let users = tokio::task::spawn_blocking(move || -> ProtocolResult<Vec<User>> {
                let mut conn = pool.get().map_err(|_| unavailable())?;
                let rows = run_for_tenant(&mut conn, scope.tenant_id, |conn| {
                    diesel::sql_query("SELECT im_user_id, username, nickname FROM mp_im.search_protocol_users($1,$2,$3,$4)")
                        .bind::<SqlUuid,_>(scope.tenant_id).bind::<BigInt,_>(scope.app_id)
                        .bind::<Text,_>(q).bind::<Integer,_>(limit).load::<DiscoveredUser>(conn)
                }).map_err(|_| unavailable())?;
                tracing::debug!(app_id=scope.app_id, count=rows.len(), "scoped IM user discovery complete");
                Ok(rows.into_iter().map(|person| display_user(person.im_user_id,Some(&person.username),person.nickname.as_deref(),None)).collect())
            }).await.map_err(|_| unavailable())??;
            if cancellation.is_cancelled() {
                return Err(cancelled());
            }
            Ok(encode_contacts_search(scope.app_id, users))
        })
    }

    /// Uses the existing protocol method identifier for public contact search.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiContactsSearch as i32
    }

    /// Bounds this directory query consistently with other display lookups.
    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Keeps directory errors independent of query text, identities and database diagnostics.
fn unavailable() -> ProtocolError {
    ProtocolError::InternalError("user discovery unavailable".into())
}
/// Discards late work after request cancellation rather than delivering obsolete search results.
fn cancelled() -> ProtocolError {
    ProtocolError::RpcError {
        code: 408,
        message: "RPC_CANCELLED".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::user_profile::display_user;
    use im_protocol::protocol::{contacts_found, user};

    /// The implemented directory method must reach the authenticated registry rather than the retirement guard.
    #[test]
    fn should_allow_registered_contact_search_through_the_protocol_guard() {
        assert!(!crate::protocol::RETIRED_UPSTREAM_METHODS
            .contains(&(ApiMethodId::ApiContactsSearch as i32 as u32)));
    }

    /// Invalid query bounds fail before a storage operation can execute.
    #[test]
    fn should_bound_search_input_before_database_access() {
        // given / when / then
        for (q, limit) in [
            ("".to_string(), 20),
            ("ab".to_string(), 20),
            ("x".repeat(65), 20),
            ("bob".to_string(), 0),
            ("bob".to_string(), 21),
        ] {
            assert!(matches!(
                normalize_search(ContactsSearchRequest { q, limit }),
                Err(ProtocolError::RpcError { code: 400, .. })
            ));
        }
        assert_eq!(
            normalize_search(ContactsSearchRequest {
                q: " Bob ".into(),
                limit: 20
            })
            .unwrap(),
            ("Bob".into(), 20)
        );
    }

    /// Public profile fields and IDs survive the protobuf response without narrowing.
    #[test]
    fn should_encode_public_usernames_and_full_width_ids_when_users_are_discovered() {
        // given
        let id = 9_007_199_254_740_993;
        let public = display_user(id, Some("bob0000000000042"), Some("Bob"), None);
        // when
        let bytes = encode_contacts_search(901, vec![public]);
        // then
        let response = ContactsSearchResponse::decode(bytes.as_slice()).unwrap();
        let contacts_found::Kind::ContactsFound(result) = response.result.unwrap().kind.unwrap();
        let user::Kind::User(person) = result.users[0].kind.as_ref().unwrap() else {
            panic!("full public profile");
        };
        assert_eq!(person.id, id);
        assert_eq!(person.username.as_deref(), Some("bob0000000000042"));
        assert_eq!(person.first_name.as_deref(), Some("Bob"));
        assert_eq!(person.phone, None);
        assert_eq!(result.results.len(), 1);
    }
}
