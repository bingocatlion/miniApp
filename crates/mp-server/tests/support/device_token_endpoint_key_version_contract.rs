use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope, DeviceTokenEndpointRepository,
    DeviceTokenOwnerRelation, RegisterDeviceTokenEndpoint,
};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

pub type Repository = Arc<dyn DeviceTokenEndpointRepository>;

pub async fn key_version_lookup_is_tenant_app_scoped(repository: Repository, token_hash: &str) {
    let tenant_id = Uuid::new_v4();
    let owner = DeviceTokenOwnerRelation {
        user_id: 91,
        device_id: 92,
    };
    let matching_key = DeviceTokenEndpointKey {
        tenant_id,
        app_id: 93,
        token_type: 1,
        app_sandbox: false,
        token_hash: token_hash.into(),
    };
    let other_app_key = DeviceTokenEndpointKey {
        app_id: 94,
        token_hash: format!("{token_hash}-other-app"),
        ..matching_key.clone()
    };
    let other_tenant_key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        token_hash: format!("{token_hash}-other-tenant"),
        ..matching_key.clone()
    };

    for key in [matching_key.clone(), other_app_key, other_tenant_key] {
        repository
            .register(RegisterDeviceTokenEndpoint {
                key,
                encrypted_token: vec![1, 2, 3],
                token_key_version: 7,
                encrypted_secret: Some(vec![4, 5, 6]),
                secret_key_version: Some(8),
                no_muted: false,
                caller: owner,
                owner_snapshot: BTreeSet::from([owner]),
                expected_version: None,
            })
            .await
            .expect("register key-version lookup fixture");
    }

    for (key_version, expected_key) in [(7, matching_key.clone()), (8, matching_key)] {
        let endpoints = repository
            .list_for_key_version(&DeviceTokenEndpointKeyVersionScope {
                tenant_id,
                app_id: 93,
                key_version,
            })
            .await
            .expect("resolve key-version index");
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].key, expected_key);
    }

    for scope in [
        DeviceTokenEndpointKeyVersionScope {
            tenant_id,
            app_id: 95,
            key_version: 7,
        },
        DeviceTokenEndpointKeyVersionScope {
            tenant_id: Uuid::new_v4(),
            app_id: 93,
            key_version: 7,
        },
        DeviceTokenEndpointKeyVersionScope {
            tenant_id,
            app_id: 93,
            key_version: 99,
        },
    ] {
        assert!(repository
            .list_for_key_version(&scope)
            .await
            .expect("resolve isolated key-version index")
            .is_empty());
    }
}
