use mp_server::repository::{
    DeviceTokenEndpointKey, DeviceTokenEndpointRepository, DeviceTokenOwnerRelation,
    RegisterDeviceTokenEndpoint,
};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

pub type Repository = Arc<dyn DeviceTokenEndpointRepository>;

pub fn request(
    key: DeviceTokenEndpointKey,
    caller: DeviceTokenOwnerRelation,
) -> RegisterDeviceTokenEndpoint {
    RegisterDeviceTokenEndpoint {
        key,
        encrypted_token: vec![1, 2, 3],
        token_key_version: 7,
        encrypted_secret: Some(vec![4, 5, 6]),
        secret_key_version: Some(8),
        no_muted: true,
        caller,
        owner_snapshot: BTreeSet::from([caller]),
        expected_version: None,
    }
}

pub async fn register_is_idempotent_and_emits_one_outbox_intent(
    repository: Repository,
    token_hash: &str,
) {
    let key = key(17, 2, false, token_hash);
    let caller = owner(7, 11);
    let first = repository
        .register(request(key.clone(), caller))
        .await
        .expect("first registration");
    let second = repository
        .register(RegisterDeviceTokenEndpoint {
            expected_version: Some(first.version),
            ..request(key.clone(), caller)
        })
        .await
        .expect("idempotent registration");

    assert_eq!(first, second);
    assert_eq!(repository.list_outbox(&key).await.expect("outbox").len(), 1);
}

pub async fn register_replaces_owner_set_and_rejects_stale_cas(
    repository: Repository,
    token_hash: &str,
) {
    let key = key(17, 2, false, token_hash);
    let first_owner = owner(7, 11);
    let second_owner = owner(8, 12);
    let first = repository
        .register(request(key.clone(), first_owner))
        .await
        .expect("first registration");
    let replaced = repository
        .register(RegisterDeviceTokenEndpoint {
            owner_snapshot: BTreeSet::from([first_owner, second_owner]),
            expected_version: Some(first.version),
            ..request(key.clone(), first_owner)
        })
        .await
        .expect("owner replacement");
    let stale = repository
        .register(RegisterDeviceTokenEndpoint {
            encrypted_token: vec![9],
            expected_version: Some(first.version),
            ..request(key.clone(), first_owner)
        })
        .await;

    assert_eq!(replaced.version, 2);
    assert_eq!(
        replaced.owner_snapshot,
        BTreeSet::from([first_owner, second_owner])
    );
    assert!(stale.is_err());
    assert_eq!(
        repository.find(&key).await.expect("find").unwrap(),
        replaced
    );
    assert_eq!(repository.list_outbox(&key).await.expect("outbox").len(), 2);
}

pub async fn unregister_removes_only_caller_and_finalizes_endpoint(
    repository: Repository,
    token_hash: &str,
) {
    let key = key(18, 9, true, token_hash);
    let first_owner = owner(7, 11);
    let second_owner = owner(8, 12);
    let initial = repository
        .register(RegisterDeviceTokenEndpoint {
            owner_snapshot: BTreeSet::from([first_owner, second_owner]),
            ..request(key.clone(), first_owner)
        })
        .await
        .expect("registration");

    assert!(repository
        .unregister(
            &key,
            first_owner,
            initial.owner_snapshot.clone(),
            Some(initial.version),
        )
        .await
        .expect("first unregister"));
    let remaining = repository.find(&key).await.expect("find").unwrap();
    assert_eq!(remaining.owner_snapshot, BTreeSet::from([second_owner]));
    assert!(repository
        .unregister(
            &key,
            second_owner,
            remaining.owner_snapshot.clone(),
            Some(2),
        )
        .await
        .expect("final unregister"));

    assert!(repository.find(&key).await.expect("find").is_none());
    let outbox = repository.list_outbox(&key).await.expect("outbox");
    assert_eq!(outbox.len(), 3);
    assert_eq!(
        outbox[2].kind,
        mp_server::repository::DeviceTokenEndpointOutboxKind::EndpointRemoved
    );
}

pub async fn assert_endpoint_is_tenant_isolated(
    repository: &Repository,
    key: &DeviceTokenEndpointKey,
) {
    let other_key = DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        ..key.clone()
    };
    assert!(repository
        .find(&other_key)
        .await
        .expect("other tenant")
        .is_none());
    assert!(repository
        .find(key)
        .await
        .expect("restart readback")
        .is_some());
}

pub async fn invalid_registration_has_zero_persistence_side_effects(
    repository: Repository,
    token_hash: &str,
) {
    let key = key(20, 2, false, token_hash);
    let caller = owner(10, 14);
    let result = repository
        .register(RegisterDeviceTokenEndpoint {
            encrypted_token: Vec::new(),
            ..request(key.clone(), caller)
        })
        .await;

    assert!(result.is_err());
    assert!(repository.find(&key).await.expect("find").is_none());
    assert!(repository
        .list_outbox(&key)
        .await
        .expect("outbox")
        .is_empty());
}

pub async fn concurrent_registers_serialize_versions(repository: Repository, token_hash: &str) {
    let key = key(21, 2, false, token_hash);
    let caller = owner(11, 15);
    let mut tasks = Vec::new();
    for index in 0..8 {
        let repository = Arc::clone(&repository);
        let key = key.clone();
        tasks.push(tokio::spawn(async move {
            repository
                .register(RegisterDeviceTokenEndpoint {
                    encrypted_token: vec![index],
                    ..request(key, caller)
                })
                .await
        }));
    }
    for task in tasks {
        task.await
            .expect("concurrent registration task")
            .expect("concurrent registration");
    }
    let endpoint = repository
        .find(&key)
        .await
        .expect("find concurrent endpoint")
        .expect("concurrent endpoint");
    assert_eq!(endpoint.version, 8);
    assert_eq!(repository.list_outbox(&key).await.expect("outbox").len(), 8);
}

pub fn key(
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: &str,
) -> DeviceTokenEndpointKey {
    DeviceTokenEndpointKey {
        tenant_id: Uuid::new_v4(),
        app_id,
        token_type,
        app_sandbox,
        token_hash: token_hash.into(),
    }
}

fn owner(user_id: i64, device_id: i64) -> DeviceTokenOwnerRelation {
    DeviceTokenOwnerRelation { user_id, device_id }
}
