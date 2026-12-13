//! Server-side storage for browser subscriptions bound to an exact device session.

use super::{push_url, WebPushError, WebPushSubscription, MAX_ENDPOINT_SIZE};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    rand::{SecureRandom, SystemRandom},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const STORAGE_DOMAIN: &[u8] = b"mp-im-web-push-subscription-v1";
const RECEIVER_KEY_LEN: usize = 65;
const SUBSCRIPTION_KEY_LEN: usize = RECEIVER_KEY_LEN + 16;

/// Authenticated owner and optimistic version of one browser subscription.
#[derive(Clone, Copy)]
pub struct WebPushBinding {
    pub tenant_id: Uuid,
    pub app_id: i64,
    pub user_id: i64,
    pub device_id: i64,
    pub auth_session_id: Uuid,
    pub version: Uuid,
}

impl WebPushBinding {
    /// Encodes the routing fields with fixed widths and a domain specific to browser subscriptions.
    fn associated_data(self) -> Vec<u8> {
        [
            STORAGE_DOMAIN,
            self.tenant_id.as_bytes(),
            &self.app_id.to_be_bytes(),
            &self.user_id.to_be_bytes(),
            &self.device_id.to_be_bytes(),
            self.auth_session_id.as_bytes(),
            self.version.as_bytes(),
        ]
        .concat()
    }
}

/// Encrypts subscriptions before they enter the IM repository.
pub struct WebPushSubscriptionCipher(LessSafeKey);

/// Retires the exact version reported invalid by the push provider.
#[cfg(feature = "gateway-bin")]
pub(super) fn retire_subscription(
    conn: &mut diesel::PgConnection,
    tenant: Uuid,
    app: i64,
    user: i64,
    device: i64,
    version: Uuid,
) -> diesel::QueryResult<bool> {
    use diesel::{
        sql_types::{BigInt, Bool, Uuid as SqlUuid},
        QueryableByName, RunQueryDsl,
    };
    #[derive(QueryableByName)]
    struct Applied {
        #[diesel(sql_type = Bool)]
        applied: bool,
    }
    diesel::sql_query("SELECT ab_im.retire_web_push_subscription($1,$2,$3,$4,$5) AS applied /* tenant_scope_via_authority */")
        .bind::<SqlUuid, _>(tenant).bind::<BigInt, _>(app).bind::<BigInt, _>(user).bind::<BigInt, _>(device)
        .bind::<SqlUuid, _>(version).get_result::<Applied>(conn).map(|result| result.applied)
}

impl WebPushSubscriptionCipher {
    /// Initializes the application-owned storage cipher.
    pub fn new(key: &[u8; 32]) -> Self {
        Self(LessSafeKey::new(
            UnboundKey::new(&AES_256_GCM, key).expect("storage key has the AES-256 key length"),
        ))
    }

    /// Seals the browser keys and endpoint to their owner and current version.
    pub fn seal(
        &self,
        binding: WebPushBinding,
        subscription: &WebPushSubscription,
    ) -> Result<Vec<u8>, WebPushError> {
        let endpoint = subscription.endpoint.as_str().as_bytes();
        let unavailable = WebPushError::SubscriptionStorageUnavailable;
        let mut plaintext = Zeroizing::new(Vec::with_capacity(
            SUBSCRIPTION_KEY_LEN + endpoint.len() + AES_256_GCM.tag_len(),
        ));
        plaintext.extend_from_slice(&subscription.receiver_key);
        plaintext.extend_from_slice(subscription.auth.as_ref());
        plaintext.extend_from_slice(endpoint);
        let mut nonce = [0; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| unavailable)?;
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(binding.associated_data()),
                &mut *plaintext,
            )
            .map_err(|_| unavailable)?;
        Ok([nonce.as_slice(), plaintext.as_slice()].concat())
    }

    /// Recovers a browser subscription for exactly the stored binding.
    pub fn open(
        &self,
        binding: WebPushBinding,
        stored: &[u8],
    ) -> Result<WebPushSubscription, WebPushError> {
        let unavailable = WebPushError::SubscriptionStorageUnavailable;
        let encrypted_fields = NONCE_LEN + AES_256_GCM.tag_len() + SUBSCRIPTION_KEY_LEN;
        if !(encrypted_fields + 1..=encrypted_fields + MAX_ENDPOINT_SIZE).contains(&stored.len()) {
            return Err(unavailable);
        }
        let (nonce, sealed) = stored.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| unavailable)?;
        let mut sealed = Zeroizing::new(sealed.to_vec());
        let plaintext = self
            .0
            .open_in_place(nonce, Aad::from(binding.associated_data()), &mut sealed)
            .map_err(|_| unavailable)?;
        let endpoint = std::str::from_utf8(&plaintext[SUBSCRIPTION_KEY_LEN..])
            .ok()
            .and_then(push_url)
            .ok_or(unavailable)?;
        let receiver_key = plaintext[..RECEIVER_KEY_LEN]
            .try_into()
            .map_err(|_| unavailable)?;
        let auth = Zeroizing::new(
            plaintext[RECEIVER_KEY_LEN..SUBSCRIPTION_KEY_LEN]
                .try_into()
                .map_err(|_| unavailable)?,
        );
        Ok(WebPushSubscription {
            endpoint,
            receiver_key,
            auth,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

    #[test]
    fn should_open_sealed_browser_keys_only_for_the_same_binding() {
        let cipher = WebPushSubscriptionCipher::new(&[17; 32]);
        let binding = WebPushBinding {
            tenant_id: Uuid::new_v4(),
            app_id: 5,
            user_id: 9_007_199_254_740_993,
            device_id: 33,
            auth_session_id: Uuid::new_v4(),
            version: Uuid::new_v4(),
        };
        let endpoint = "https://push.example.test/a-nonpublic-endpoint";
        let mut receiver = [23; 65];
        receiver[0] = 4;
        let auth = [58; 16];
        let subscription = WebPushSubscription::new(
            endpoint,
            &URL_SAFE_NO_PAD.encode(receiver),
            &URL_SAFE_NO_PAD.encode(auth),
        )
        .unwrap();

        let stored = cipher.seal(binding, &subscription).unwrap();

        assert!(!stored
            .windows(endpoint.len())
            .any(|field| field == endpoint.as_bytes()));
        assert!(!stored.windows(auth.len()).any(|field| field == auth));
        assert_ne!(stored, cipher.seal(binding, &subscription).unwrap());
        let recovered = cipher.open(binding, &stored).unwrap();
        assert_eq!(recovered.endpoint.as_str(), endpoint);
        assert_eq!(recovered.receiver_key, receiver);
        assert_eq!(*recovered.auth, auth);
        for different in [
            WebPushBinding {
                tenant_id: Uuid::new_v4(),
                ..binding
            },
            WebPushBinding {
                app_id: 6,
                ..binding
            },
            WebPushBinding {
                user_id: binding.user_id + 1,
                ..binding
            },
            WebPushBinding {
                device_id: 34,
                ..binding
            },
            WebPushBinding {
                auth_session_id: Uuid::new_v4(),
                ..binding
            },
            WebPushBinding {
                version: Uuid::new_v4(),
                ..binding
            },
        ] {
            assert!(cipher.open(different, &stored).is_err());
        }
        let mut changed = stored.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(cipher.open(binding, &changed).is_err());
        assert!(cipher.open(binding, &stored[..12]).is_err());
        assert!(WebPushSubscriptionCipher::new(&[18; 32])
            .open(binding, &stored)
            .is_err());
    }
}
