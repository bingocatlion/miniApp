use mp_server::updates::types::{
    decode_event_msgpack, encode_event_msgpack, UpdatesEvent, WireEvent,
};
use uuid::Uuid;

#[test]
fn should_round_trip_policy_changed_event_with_full_scope_and_version() {
    let tenant_id = Uuid::new_v4();
    let event = UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: tenant_id.to_string(),
        app_id: 11,
        user_id: 22,
        policy_version: 7,
        request_id: "req-7".to_string(),
        origin_node_id: Some("node-a".to_string()),
    };

    let decoded = decode_event_msgpack(&encode_event_msgpack(&event).expect("encode event"))
        .expect("decode event");
    assert!(matches!(
        decoded,
        UpdatesEvent::AuthorizationPolicyChanged {
            policy_version: 7,
            ..
        }
    ));
}

#[test]
fn should_preserve_policy_changed_event_in_wire_conversion() {
    let event = UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: Uuid::new_v4().to_string(),
        app_id: 11,
        user_id: 22,
        policy_version: 3,
        request_id: "req-3".to_string(),
        origin_node_id: None,
    };

    let wire = WireEvent::from_domain(&event);
    let round_trip = wire.to_domain().expect("wire event must decode");
    match (round_trip, event) {
        (
            UpdatesEvent::AuthorizationPolicyChanged {
                tenant_id: actual_tenant,
                app_id: actual_app,
                user_id: actual_user,
                policy_version: actual_version,
                request_id: actual_request,
                origin_node_id: actual_origin,
            },
            UpdatesEvent::AuthorizationPolicyChanged {
                tenant_id: expected_tenant,
                app_id: expected_app,
                user_id: expected_user,
                policy_version: expected_version,
                request_id: expected_request,
                origin_node_id: expected_origin,
            },
        ) => {
            assert_eq!(actual_tenant, expected_tenant);
            assert_eq!(actual_app, expected_app);
            assert_eq!(actual_user, expected_user);
            assert_eq!(actual_version, expected_version);
            assert_eq!(actual_request, expected_request);
            assert_eq!(actual_origin, expected_origin);
        }
        (actual, expected) => panic!("unexpected wire conversion: {actual:?} vs {expected:?}"),
    }
}

#[test]
fn should_reject_invalid_policy_changed_event_scope_or_version() {
    let invalid_tenant = UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: "not-a-uuid".to_string(),
        app_id: 11,
        user_id: 22,
        policy_version: 1,
        request_id: "req".to_string(),
        origin_node_id: None,
    };
    assert!(mp_server::updates::types::validate_policy_changed_event(&invalid_tenant).is_err());

    let invalid_version = UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: Uuid::new_v4().to_string(),
        app_id: 11,
        user_id: 22,
        policy_version: 0,
        request_id: "req".to_string(),
        origin_node_id: None,
    };
    assert!(mp_server::updates::types::validate_policy_changed_event(&invalid_version).is_err());
}

#[test]
fn should_accept_only_strictly_new_policy_versions_per_tenant_scope() {
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
    use mp_server::updates::event_bus::consumer::WriteEventConsumer;
    use mp_server::updates::event_bus::InMemoryBasuEventBus;
    use mp_server::updates::traits::cleanup::CleanupTaskStore;
    use mp_server::updates::traits::counters::QtsCounter;
    use mp_server::updates::traits::event_bus::UpdatesEventProducer;
    use std::sync::Arc;

    let bus = InMemoryBasuEventBus::new();
    let consumer = WriteEventConsumer::new(
        bus.clone(),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    );
    let tenant_a = Uuid::new_v4().to_string();
    let tenant_b = Uuid::new_v4().to_string();
    let event = |tenant_id: &str, app_id: i64, user_id: i64, version: i64, request: &str| {
        UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id,
            user_id,
            policy_version: version,
            request_id: request.to_string(),
            origin_node_id: Some("node-a".to_string()),
        }
    };

    bus.publish(event(&tenant_a, 11, 22, 1, "r1")).unwrap();
    bus.publish(event(&tenant_a, 11, 22, 1, "r1-duplicate"))
        .unwrap();
    bus.publish(event(&tenant_a, 11, 22, 0, "r0-invalid"))
        .unwrap();
    bus.publish(event(&tenant_a, 11, 22, 2, "r2")).unwrap();
    bus.publish(event(&tenant_a, 11, 23, 1, "r-other-user"))
        .unwrap();
    bus.publish(event(&tenant_b, 11, 22, 5, "r-other-tenant"))
        .unwrap();

    assert_eq!(consumer.consume_once(10), 6);
    assert_eq!(
        consumer.authorization_policy_version(&tenant_a, 11, 22),
        Some(2)
    );
    assert_eq!(
        consumer.authorization_policy_version(&tenant_a, 11, 23),
        Some(1)
    );
    assert_eq!(
        consumer.authorization_policy_version(&tenant_b, 11, 22),
        Some(5)
    );
}

/// The version watermark uses the tenant identity across valid UUID spellings.
#[test]
fn should_share_policy_version_across_equivalent_tenant_uuid_spellings() {
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
    use mp_server::updates::event_bus::consumer::WriteEventConsumer;
    use mp_server::updates::event_bus::dead_letter_store::InMemoryDeadLetterStore;
    use mp_server::updates::event_bus::InMemoryBasuEventBus;
    use mp_server::updates::traits::event_bus::UpdatesEventProducer;
    use std::sync::Arc;

    let bus = InMemoryBasuEventBus::new();
    let consumer = WriteEventConsumer::new(
        bus.clone(),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()),
        Arc::new(MemoryCleanupTaskStore::default()),
    )
    .with_dead_letter_store(Arc::new(InMemoryDeadLetterStore::new(10)));
    let tenant_id = Uuid::parse_str("12345678-9abc-4def-8123-123456789abc").unwrap();
    let canonical = tenant_id.to_string();
    let alternate = tenant_id.simple().to_string().to_uppercase();
    for (tenant, version) in [(&canonical, 7), (&alternate, 3)] {
        bus.publish(UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant.clone(),
            app_id: 11,
            user_id: 22,
            policy_version: version,
            request_id: format!("policy-version-{version}"),
            origin_node_id: Some("node-a".into()),
        })
        .unwrap();
    }
    assert_eq!(consumer.consume_once(10), 2);
    assert_eq!(consumer.dead_letter_count(), 0);
    assert_eq!(
        consumer.authorization_policy_version(&canonical, 11, 22),
        Some(7)
    );
    assert_eq!(
        consumer.authorization_policy_version(&alternate, 11, 22),
        Some(7)
    );
}

/// A read that completes after a cluster invalidation cannot repopulate an older policy.
#[test]
fn should_reject_late_policy_cache_fill_after_newer_cluster_invalidation() {
    use mp_server::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
    use mp_server::services::authorization_policy_cache::AuthorizationPolicyCache;

    let scope = AuthorizationPolicyScope {
        tenant_id: Uuid::new_v4(),
        app_id: 11,
        user_id: 22,
    };
    let cache = AuthorizationPolicyCache::default();
    let actor = Uuid::new_v4();
    let old = AuthorizationPolicyEntity::new(scope.clone(), 30, 2, actor);
    let current = AuthorizationPolicyEntity::new(scope.clone(), 60, 3, actor);

    cache.invalidate_if_version_at_most(&scope, current.version);
    cache.put(old);
    assert!(
        cache.get(&scope).is_none(),
        "a late version 2 response must not refill a cache invalidated at version 3"
    );

    cache.put(current.clone());
    cache.invalidate_if_version_at_most(&scope, current.version - 1);
    assert_eq!(cache.get(&scope), Some(current));
}

#[test]
fn should_invalidate_policy_cache_once_when_newer_version_arrives() {
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
    use mp_server::updates::event_bus::consumer::AuthorizationPolicyCacheInvalidator;
    use mp_server::updates::event_bus::consumer::WriteEventConsumer;
    use mp_server::updates::event_bus::InMemoryBasuEventBus;
    use mp_server::updates::traits::cleanup::CleanupTaskStore;
    use mp_server::updates::traits::counters::QtsCounter;
    use mp_server::updates::traits::event_bus::UpdatesEventProducer;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, i64, i64, i64)>>);

    impl AuthorizationPolicyCacheInvalidator for Recorder {
        fn invalidate_authorization_policy(
            &self,
            tenant_id: &str,
            app_id: i64,
            user_id: i64,
            policy_version: i64,
        ) {
            self.0
                .lock()
                .unwrap()
                .push((tenant_id.to_string(), app_id, user_id, policy_version));
        }
    }

    let bus = InMemoryBasuEventBus::new();
    let recorder = Arc::new(Recorder::default());
    let consumer = WriteEventConsumer::new(
        bus.clone(),
        Arc::new(UpdateStateManager::new()),
        Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
        Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
    )
    .with_authorization_policy_cache_invalidator(recorder.clone());
    let tenant_id = Uuid::new_v4().to_string();
    let event = |version: i64| UpdatesEvent::AuthorizationPolicyChanged {
        tenant_id: tenant_id.clone(),
        app_id: 11,
        user_id: 22,
        policy_version: version,
        request_id: format!("req-{version}"),
        origin_node_id: Some("node-a".to_string()),
    };

    bus.publish(event(2)).unwrap();
    bus.publish(event(2)).unwrap();
    bus.publish(event(1)).unwrap();
    bus.publish(event(3)).unwrap();

    assert_eq!(consumer.consume_once(10), 4);
    assert_eq!(
        recorder.0.lock().unwrap().as_slice(),
        &[(tenant_id.clone(), 11, 22, 2), (tenant_id, 11, 22, 3),]
    );
}

#[test]
fn should_invalidate_matching_scope_on_both_nodes_without_touching_siblings() {
    use mp_server::messaging::update_state::UpdateStateManager;
    use mp_server::repository::{AuthorizationPolicyEntity, AuthorizationPolicyScope};
    use mp_server::services::authorization_policy_cache::AuthorizationPolicyCache;
    use mp_server::updates::backends::memory::{MemoryCleanupTaskStore, MemoryQtsCounter};
    use mp_server::updates::event_bus::consumer::WriteEventConsumer;
    use mp_server::updates::event_bus::InMemoryBasuEventBus;
    use mp_server::updates::traits::cleanup::CleanupTaskStore;
    use mp_server::updates::traits::counters::QtsCounter;
    use mp_server::updates::traits::event_bus::UpdatesEventProducer;
    use std::sync::Arc;

    let tenant_id = Uuid::new_v4();
    let matching = AuthorizationPolicyScope {
        tenant_id,
        app_id: 11,
        user_id: 22,
    };
    let sibling_app = AuthorizationPolicyScope {
        tenant_id,
        app_id: 12,
        user_id: 22,
    };
    let sibling_user = AuthorizationPolicyScope {
        tenant_id,
        app_id: 11,
        user_id: 23,
    };
    let make_cache = || {
        let cache = Arc::new(AuthorizationPolicyCache::default());
        for scope in [&matching, &sibling_app, &sibling_user] {
            cache.put(AuthorizationPolicyEntity::new(
                scope.clone(),
                30,
                4,
                Uuid::new_v4(),
            ));
        }
        cache
    };
    let cache_a = make_cache();
    let cache_b = make_cache();
    let bus_a = InMemoryBasuEventBus::new();
    let bus_b = InMemoryBasuEventBus::new();
    let consumer = |bus: InMemoryBasuEventBus, cache: Arc<AuthorizationPolicyCache>| {
        WriteEventConsumer::new(
            bus,
            Arc::new(UpdateStateManager::new()),
            Arc::new(MemoryQtsCounter::default()) as Arc<dyn QtsCounter>,
            Arc::new(MemoryCleanupTaskStore::default()) as Arc<dyn CleanupTaskStore>,
        )
        .with_authorization_policy_cache_invalidator(cache)
    };
    let consumer_a = consumer(bus_a.clone(), cache_a.clone());
    let consumer_b = consumer(bus_b.clone(), cache_b.clone());
    let publish = |bus: &InMemoryBasuEventBus, version: i64, request_id: &str| {
        bus.publish(UpdatesEvent::AuthorizationPolicyChanged {
            tenant_id: tenant_id.to_string(),
            app_id: matching.app_id,
            user_id: matching.user_id,
            policy_version: version,
            request_id: request_id.to_string(),
            origin_node_id: Some("node-a".to_string()),
        })
        .unwrap();
    };
    for bus in [&bus_a, &bus_b] {
        publish(bus, 3, "stale-v3");
        publish(bus, 4, "current-v4");
        publish(bus, 4, "duplicate-v4");
    }

    assert_eq!(consumer_a.consume_once(10), 3);
    assert_eq!(consumer_b.consume_once(10), 3);
    assert!(cache_a.get(&matching).is_none());
    assert!(cache_b.get(&matching).is_none());
    assert!(cache_a.get(&sibling_app).is_some());
    assert!(cache_b.get(&sibling_app).is_some());
    assert!(cache_a.get(&sibling_user).is_some());
    assert!(cache_b.get(&sibling_user).is_some());
    assert_eq!(
        consumer_a.authorization_policy_version(&tenant_id.to_string(), 11, 22),
        Some(4)
    );
    assert_eq!(
        consumer_b.authorization_policy_version(&tenant_id.to_string(), 11, 22),
        Some(4)
    );
}
