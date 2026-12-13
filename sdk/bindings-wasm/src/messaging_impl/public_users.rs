/// Public browser-safe user projection; protocol identifiers never pass through JavaScript Number.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImPublicUser {
    user_id: String,
    username: Option<String>,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    presence: Option<ImPublicPresence>,
}

/// Browser-safe public presence without the device inventory or a last-seen timestamp.
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
enum ImPublicPresence {
    Online {
        #[serde(rename = "expiresAt")]
        expires_at: i64,
    },
    Offline,
}

/// Publishes the discovery projection together with the generated WASM declarations.
#[wasm_bindgen(typescript_custom_section)]
const IM_PUBLIC_USER_TYPES: &str = r#"
export type ImPublicPresence = { state: 'online'; expiresAt: number } | { state: 'offline' };

export interface ImPublicUser {
  userId: string;
  username: string | null;
  displayName: string;
  presence?: ImPublicPresence;
}
"#;

/// Builds only public fields, preserving exact identities from the protocol response.
fn project_im_public_user(value: &User, include_presence: bool) -> Option<ImPublicUser> {
    let user::Kind::User(person) = value.kind.as_ref()? else {
        return None;
    };
    if person.id <= 0 {
        return None;
    }
    let display_name = [person.first_name.as_deref(), person.last_name.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let display_name = if display_name.is_empty() {
        person.username.clone().unwrap_or_else(|| "用户".into())
    } else {
        display_name
    };
    let presence = if include_presence {
        match person
            .status
            .as_ref()
            .and_then(|status| status.kind.as_ref())
        {
            Some(user_status::Kind::UserStatusOnline(status)) if status.expires > 0 => {
                Some(ImPublicPresence::Online {
                    expires_at: i64::from(status.expires) * 1_000,
                })
            }
            Some(user_status::Kind::UserStatusOffline(_)) => Some(ImPublicPresence::Offline),
            _ => None,
        }
    } else {
        None
    };
    Some(ImPublicUser {
        user_id: person.id.to_string(),
        username: person.username.clone(),
        display_name,
        presence,
    })
}

/// Reads only this client's negotiated runtime, including the transport's currently confirmed scope.
async fn confirmed_user_session(
    instance: Arc<Mutex<Option<ProtocolRuntimeState>>>,
) -> std::result::Result<AccountSession, JsValue> {
    let state = confirmed_user_runtime(&instance).await?;
    Ok(AccountSession::from_runtime(
        state.protocol_user_id,
        &state.runtime,
    ))
}

/// Captures the instance runtime only while its app and account match Wire2 authentication.
async fn confirmed_user_runtime(
    instance: &Mutex<Option<ProtocolRuntimeState>>,
) -> std::result::Result<ProtocolRuntimeState, JsValue> {
    let state = instance.lock().await.clone().ok_or_else(|| {
        to_js_sdk_error(
            "NotReady",
            "configure this client's authenticated IM runtime first",
        )
    })?;
    let scope = ProtocolClientRpcTransport::from_runtime(&state.runtime)
        .envelope_sync_scope()
        .ok_or_else(|| to_js_sdk_error("NotReady", "this client has no confirmed IM connection"))?;
    if scope.app_id != state.app_id || scope.account_user_id() != Some(state.protocol_user_id) {
        return Err(to_js_sdk_error(
            "InvalidIdentity",
            "confirmed user scope does not match this client",
        ));
    }
    Ok(state)
}

/// Executes bounded contact search without consulting the legacy global protocol runtime.
fn search_im_users_promise(
    instance: Arc<Mutex<Option<ProtocolRuntimeState>>>,
    query: String,
    limit: i32,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = confirmed_user_session(instance).await?;
        let query = query.trim();
        if !(3..=64).contains(&query.chars().count()) || !(1..=20).contains(&limit) {
            return Err(to_js_sdk_error(
                "InvalidInput",
                "user search requires 3..64 characters and limit 1..20",
            ));
        }
        let response = session
            .contacts_search(ContactsSearchRequest {
                q: query.to_owned(),
                limit,
            })
            .await
            .map_err(map_core_error)?;
        let users = match response.result.and_then(|result| result.kind) {
            Some(contacts_found::Kind::ContactsFound(result)) => result
                .users
                .iter()
                .filter_map(|user| project_im_public_user(user, false))
                .collect::<Vec<_>>(),
            None => {
                return Err(to_js_sdk_error(
                    "SerializationError",
                    "user search response is missing",
                ))
            }
        };
        users
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(|_| to_js_sdk_error("SerializationError", "could not encode public users"))
    })
}

/// Reads one exact public identity through the existing authenticated user profile method.
fn get_im_user_profile_promise(
    instance: Arc<Mutex<Option<ProtocolRuntimeState>>>,
    user_id: String,
) -> Promise {
    wasm_bindgen_futures::future_to_promise(async move {
        let session = confirmed_user_session(instance).await?;
        let id = user_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == user_id)
            .ok_or_else(|| {
                to_js_sdk_error(
                    "InvalidInput",
                    "user ID must be a positive decimal i64 string",
                )
            })?;
        let response = session
            .users_get_full_user(UsersGetFullUserRequest {
                id: Some(InputUser {
                    kind: Some(input_user::Kind::InputUser(InputUserCtor {
                        user_id: id,
                        access_hash: 0,
                        app_id: None,
                    })),
                }),
            })
            .await
            .map_err(map_core_error)?;
        let Some(users_user_full::Kind::UsersUserFull(result)) =
            response.result.and_then(|result| result.kind)
        else {
            return Err(to_js_sdk_error(
                "SerializationError",
                "user profile response is missing",
            ));
        };
        let person = result
            .users
            .iter()
            .filter_map(|user| project_im_public_user(user, true))
            .find(|person| person.user_id == user_id)
            .ok_or_else(|| {
                to_js_sdk_error(
                    "InvalidIdentity",
                    "user profile does not match the requested identity",
                )
            })?;
        person
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(|_| to_js_sdk_error("SerializationError", "could not encode public profile"))
    })
}

#[cfg(test)]
mod public_profile_tests {
    use super::*;
    use im_protocol::protocol::{
        UserCtor, UserStatus, UserStatusOfflineCtor, UserStatusOnlineCtor,
    };

    /// Only exact profile reads expose online expiry and explicit offline presence.
    #[test]
    fn projects_scoped_presence_without_last_seen_or_search_status() {
        let value = |kind| User {
            kind: Some(user::Kind::User(UserCtor {
                id: 9_007_199_254_740_993,
                username: Some("bob0000000000042".into()),
                status: Some(UserStatus { kind: Some(kind) }),
                ..Default::default()
            })),
        };
        let online = value(user_status::Kind::UserStatusOnline(UserStatusOnlineCtor {
            expires: 1_790_000_030,
        }));
        let offline = value(user_status::Kind::UserStatusOffline(
            UserStatusOfflineCtor { was_online: 0 },
        ));
        let projected = project_im_public_user(&online, true).expect("public identity");
        assert_eq!(projected.user_id, "9007199254740993");
        assert!(matches!(
            projected.presence,
            Some(ImPublicPresence::Online {
                expires_at: 1_790_000_030_000,
            })
        ));
        assert!(matches!(
            project_im_public_user(&offline, true).and_then(|user| user.presence),
            Some(ImPublicPresence::Offline)
        ));
        assert!(project_im_public_user(&online, false)
            .expect("directory identity")
            .presence
            .is_none());
    }
}
