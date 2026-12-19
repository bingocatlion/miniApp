use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn backend_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(relative_path: &str) -> String {
    fs::read_to_string(backend_root().join(relative_path))
        .unwrap_or_else(|error| panic!("read {relative_path}: {error}"))
}

fn collect_sql_files(directory: &std::path::Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read SQL directory {}: {error}", directory.display()))
    {
        let entry = entry.unwrap_or_else(|error| panic!("read SQL directory entry: {error}"));
        let path = entry.path();
        if path.is_dir() {
            collect_sql_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "sql") {
            files.push(path);
        }
    }
}

fn collect_rust_files(directory: &std::path::Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read Rust directory {}: {error}", directory.display()))
    {
        let entry = entry.unwrap_or_else(|error| panic!("read Rust directory entry: {error}"));
        let path = entry.path();
        if path.is_dir() {
            collect_rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

fn normalized_sql_column_name(line: &str) -> Option<String> {
    let line = line.trim_start();
    if line.starts_with("--") || line.is_empty() {
        return None;
    }

    let column_name = line.split_whitespace().next()?.trim_end_matches(',');
    if matches!(
        column_name.to_ascii_uppercase().as_str(),
        "CONSTRAINT" | "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN" | "INDEX" | "KEY"
    ) {
        return None;
    }

    Some(
        column_name
            .trim_matches(|character| matches!(character, '`' | '"' | '[' | ']'))
            .to_ascii_lowercase(),
    )
}

/// Verifies current platform acceptance records and their generated checklist projection.
#[test]
fn implemented_rpc_terminal_gates_require_versioned_acceptance_evidence() {
    use std::collections::BTreeSet;
    use std::path::{Component, Path};

    let evidence: Value =
        serde_json::from_str(&read("config/rpc_acceptance_evidence.json")).unwrap();
    let inventory: Value =
        serde_json::from_str(&read("docs/Backend_RPC_Stub方法清单_2026-07-14.json")).unwrap();
    let workspace = backend_root().join("../..");
    let method_names = ["API_ACCOUNT_SETAUTHORIZATIONTTL", "API_UK_AUTH_LOGOUT"];
    let gate_names = [
        "postgresql",
        "scylladb",
        "updates_pts_qts_seq_verified",
        "native_sdk_verified",
        "wasm_sdk_verified",
        "ios_android_flutter_web_bindings_verified",
        "single_node_and_cluster_verified",
        "observability_and_sensitive_logging_verified",
        "acceptance_evidence_recorded",
    ];
    let evidence_methods = evidence["platform"]["im_session_rpcs"]["methods"]
        .as_object()
        .expect("current platform session RPC evidence is missing");
    assert_eq!(
        evidence_methods
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        method_names.into_iter().collect()
    );

    for (method, entry) in evidence_methods {
        let gates = entry["gates"].as_object().expect("expected gate evidence");
        assert_eq!(
            gates.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            gate_names.into_iter().collect(),
            "invalid platform acceptance scope for {method}"
        );
        let checklist = &inventory["methods"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == method.as_str())
            .expect("expected runtime method in the inventory")["checklist"];

        let passed = |gate: &str| {
            gates[gate]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["status"] == "passed")
        };
        for (gate, records) in gates {
            let records = records.as_array().expect("gate must list evidence records");
            assert!(!records.is_empty(), "{method}.{gate} has no evidence");
            for record in records {
                let status = record["status"].as_str().unwrap();
                let detail_field = match status {
                    "passed" => "verification",
                    "pending" => "reason",
                    _ => panic!("{method}.{gate} evidence has invalid status {status}"),
                };
                let source = Path::new(record["source"].as_str().expect("evidence source path"));
                assert!(
                    source
                        .components()
                        .all(|component| matches!(component, Component::Normal(_)))
                        && workspace.join(source).is_file(),
                    "{method}.{gate} source {} must be a versioned project path",
                    source.display()
                );
                assert!(
                    record[detail_field]
                        .as_str()
                        .is_some_and(|detail| !detail.trim().is_empty()),
                    "{method}.{gate} {status} evidence lacks {detail_field}"
                );
            }
            if !matches!(
                gate.as_str(),
                "postgresql" | "scylladb" | "acceptance_evidence_recorded"
            ) {
                assert_eq!(
                    checklist[gate],
                    passed(gate),
                    "{method}.{gate} checklist drift"
                );
            }
        }
        assert_eq!(
            checklist["platform_database_backends_verified"],
            passed("postgresql") && passed("scylladb"),
            "{method} database checklist must reflect both supported backends"
        );
        assert_eq!(checklist["six_native_database_backends_verified"], false);
        assert_eq!(checklist["acceptance_evidence_recorded"], false);
    }
}

#[test]
fn final_acceptance_gate_requires_global_inventory_completion() {
    // The generator lives in this crate's tools/ (upstream crates/backend/tools, copied whole in f2).
    let generator_path = backend_root().join("tools/generate_backend_rpc_stub_inventory.sh");
    let generator = fs::read_to_string(&generator_path)
        .unwrap_or_else(|error| panic!("read {}: {error}", generator_path.display()));
    assert!(
        generator.contains("all(.runtime_registration == \"implemented_handler\")"),
        "final acceptance must remain closed until every fixed-scope RPC is implemented"
    );
}

#[test]
fn init_connection_must_not_retain_a_sql_only_device_metadata_bypass() {
    let protocol_server = read("src/messaging/protocol_server.rs");
    assert!(
        !protocol_server.contains("fn update_protocol_device_metadata("),
        "InitConnection metadata must not bypass the native DeviceProfileRepository contract"
    );
}

/// Keeps the generated inventory aligned with the retirement table used by both Wire2 gateways.
#[test]
fn retired_wire2_inventory_matches_the_shared_gateway_policy() {
    use im_protocol::protocol::ApiMethodId;
    use std::collections::BTreeMap;

    let inventory: Value =
        serde_json::from_str(&read("docs/Backend_RPC_Stub方法清单_2026-07-14.json")).unwrap();
    let records = inventory["retired_wire2_methods"]
        .as_array()
        .expect("Wire2 retirement inventory is missing");
    let mut actual = BTreeMap::new();
    for record in records {
        let id = i32::try_from(record["method_id"].as_i64().unwrap()).unwrap();
        assert!(
            actual
                .insert(id, record["name"].as_str().unwrap())
                .is_none(),
            "duplicate retired method ID {id}"
        );
    }
    let retired = mp_im::protocol::RETIRED_UPSTREAM_METHODS;
    let expected = retired
        .iter()
        .map(|id| {
            let signed_id = *id as i32;
            (
                signed_id,
                ApiMethodId::try_from(signed_id).unwrap().as_str_name(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(retired.len(), expected.len());
    assert_eq!(actual, expected);
    for method in inventory["methods"].as_array().unwrap() {
        let id = i32::try_from(method["method_id"].as_i64().unwrap()).unwrap();
        assert_eq!(
            method["runtime_registration"] == "retired",
            actual.contains_key(&id),
            "retired descriptor classification mismatch for {id}"
        );
    }
}

/// Locks the removed account entry points while keeping their protocol IDs reserved.
#[test]
fn retired_auth_inventory_matches_the_platform_rpc_surface() {
    let inventory: Value =
        serde_json::from_str(&read("docs/Backend_RPC_Stub方法清单_2026-07-14.json")).unwrap();
    let retired = inventory["retired_auth_methods"].as_array().unwrap();
    let names: Vec<_> = retired
        .iter()
        .map(|method| method["wire_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "auth.acceptLoginToken",
            "auth.bindTempAuthKey",
            "auth.cancelCode",
            "auth.checkPaidAuth",
            "auth.checkPassword",
            "auth.checkRecoveryPassword",
            "auth.dropTempAuthKeys",
            "auth.exportLoginToken",
            "auth.finishPasskeyLogin",
            "auth.importAuthorization",
            "auth.importBotAuthorization",
            "auth.importLoginToken",
            "auth.importWebTokenAuthorization",
            "auth.initPasskeyLogin",
            "auth.login",
            "auth.recoverPassword",
            "auth.refreshToken",
            "auth.register",
            "auth.reportMissingCode",
            "auth.requestFirebaseSms",
            "auth.requestPasswordRecovery",
            "auth.resendCode",
            "auth.resetLoginEmail",
            "auth.sendCode",
            "auth.signIn",
            "auth.signUp",
            "auth.verifyDevice",
        ]
    );
    let ids: std::collections::BTreeSet<_> = retired
        .iter()
        .map(|method| method["method_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids.len(), names.len(), "each removed route has its own ID");
    assert!(ids.contains(&-1_429_752_041), "auth.signUp keeps its ID");
}

#[test]
fn rpc_stub_inventory_tracks_implemented_account_security_routes() {
    let inventory_path = backend_root().join("docs/Backend_RPC_Stub方法清单_2026-07-14.json");
    let inventory: Value = serde_json::from_str(
        &fs::read_to_string(&inventory_path)
            .unwrap_or_else(|error| panic!("read {}: {error}", inventory_path.display())),
    )
    .expect("stub inventory must be valid JSON");

    let accounting = &inventory["accounting"];
    let device_token_routes_enabled = device_token_public_gate_passed();
    assert_eq!(accounting["stub_catalog_members"], 204);
    assert_eq!(accounting["effective_runtime_soft_success_stubs"], 0);
    assert_eq!(
        accounting["effective_runtime_unsupported"],
        if device_token_routes_enabled {
            197
        } else {
            199
        }
    );
    assert_eq!(accounting["retired_runtime_methods"], 1);
    assert_eq!(accounting["partial_runtime_handlers"], 1);
    assert_eq!(accounting["overridden_duplicate_stubs"], 0);
    assert_eq!(accounting["sdk_used"], 204);

    let methods = inventory["methods"]
        .as_array()
        .expect("inventory methods must be an array");
    assert_eq!(methods.len(), 204);
    assert!(methods.iter().all(|method| {
        method["request_type"].is_string()
            && method["response_type"].is_string()
            && method["sdk_used"] == Value::Bool(true)
            && method["api_method_id_persisted"] == Value::Bool(false)
    }));
    assert!(methods
        .iter()
        .filter(|method| {
            !matches!(
                method["name"].as_str(),
                Some(
                    "API_ACCOUNT_SETAUTHORIZATIONTTL"
                        | "API_UK_AUTH_LOGOUT"
                        | "API_MESSAGES_GETDHCONFIG"
                        | "API_INITCONNECTION"
                        | "API_MESSAGES_REORDERPINNEDFORUMTOPICS",
                )
            ) && !(device_token_routes_enabled
                && matches!(
                    method["name"].as_str(),
                    Some("API_ACCOUNT_REGISTERDEVICE" | "API_ACCOUNT_UNREGISTERDEVICE")
                ))
        })
        .all(|method| {
            method["runtime_registration"] == "effective_unsupported"
                && method["method_descriptor"]["owner"] == "unsupported_rpc_handler"
                && method["method_descriptor"]["implementation_status"] == "unsupported"
                && method["checklist"]["real_business_handler"] == Value::Bool(false)
        }));
    let retired_forum_reorder = methods
        .iter()
        .find(|method| method["name"] == "API_MESSAGES_REORDERPINNEDFORUMTOPICS")
        .expect("the retired forum method remains in the fixed baseline");
    assert_eq!(retired_forum_reorder["runtime_registration"], "retired");
    assert_eq!(
        retired_forum_reorder["method_descriptor"]["owner"],
        "retired_wire2"
    );
    assert_eq!(
        retired_forum_reorder["checklist"]["real_business_handler"],
        false
    );
    let authorization_ttl = methods
        .iter()
        .find(|method| method["name"] == "API_ACCOUNT_SETAUTHORIZATIONTTL")
        .expect("authorization TTL inventory entry");
    assert_eq!(
        authorization_ttl["runtime_registration"],
        "implemented_handler"
    );
    assert_eq!(
        authorization_ttl["method_descriptor"]["owner"],
        "auth_handlers"
    );
    assert_eq!(
        authorization_ttl["method_descriptor"]["implementation_status"],
        "implemented"
    );
    assert_eq!(
        authorization_ttl["checklist"]["real_business_handler"],
        true
    );
    assert_eq!(
        authorization_ttl["checklist"]["acceptance_evidence_recorded"], false,
        "final acceptance remains pending while the fixed RPC scope is incomplete"
    );
    let dh_config = methods
        .iter()
        .find(|method| method["name"] == "API_MESSAGES_GETDHCONFIG")
        .expect("DH config inventory entry");
    assert_eq!(dh_config["runtime_registration"], "implemented_handler");
    assert_eq!(
        dh_config["method_descriptor"]["owner"],
        "dh_config_handlers"
    );
    assert_eq!(
        dh_config["method_descriptor"]["implementation_status"],
        "implemented"
    );
    assert_eq!(dh_config["checklist"]["real_business_handler"], true);
    assert_eq!(
        dh_config["checklist"]["acceptance_evidence_recorded"], false,
        "global acceptance remains pending while the fixed RPC scope is incomplete"
    );
    let init_connection = methods
        .iter()
        .find(|method| method["name"] == "API_INITCONNECTION")
        .expect("InitConnection inventory entry");
    assert_eq!(init_connection["runtime_registration"], "partial_handler");
    assert_eq!(
        init_connection["method_descriptor"]["owner"],
        "init_connection_handler"
    );
    assert_eq!(
        init_connection["method_descriptor"]["implementation_status"],
        "partial"
    );
    for gate in [
        "six_native_database_backends_verified",
        "native_sdk_verified",
        "wasm_sdk_verified",
        "ios_android_flutter_web_bindings_verified",
        "single_node_and_cluster_verified",
        "acceptance_evidence_recorded",
    ] {
        assert_eq!(
            init_connection["checklist"][gate], false,
            "InitConnection must remain incomplete at {gate}"
        );
    }
    let tl_logout = methods
        .iter()
        .find(|method| method["name"] == "API_UK_AUTH_LOGOUT")
        .expect("TL logout inventory entry");
    assert_eq!(tl_logout["runtime_registration"], "implemented_handler");
    assert_eq!(tl_logout["method_descriptor"]["owner"], "auth_handlers");
    assert_eq!(
        tl_logout["method_descriptor"]["implementation_status"],
        "implemented"
    );
    assert_eq!(tl_logout["checklist"]["real_business_handler"], true);
    assert_eq!(
        tl_logout["checklist"]["acceptance_evidence_recorded"], false,
        "final acceptance remains pending until the global remediation exit gate closes"
    );
    let delete_history = methods
        .iter()
        .find(|method| method["name"] == "API_MESSAGES_DELETEHISTORY")
        .expect("delete history inventory entry");
    assert_eq!(
        delete_history["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        delete_history["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        delete_history["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    assert_eq!(delete_history["checklist"]["real_business_handler"], false);
    let unread_reactions = methods
        .iter()
        .find(|method| method["name"] == "API_MESSAGES_GETUNREADREACTIONS")
        .expect("unread reactions inventory entry");
    assert_eq!(
        unread_reactions["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        unread_reactions["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        unread_reactions["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    assert_eq!(
        unread_reactions["checklist"]["real_business_handler"],
        false
    );
    for name in [
        "API_MESSAGES_GETSTICKERS",
        "API_MESSAGES_GETAVAILABLEEFFECTS",
        "API_MESSAGES_GETAVAILABLEREACTIONS",
        "API_MESSAGES_GETATTACHMENUBOTS",
        "API_MESSAGES_GETDEFAULTHISTORYTTL",
        "API_MESSAGES_GETSAVEDREACTIONTAGS",
        "API_MESSAGES_GETMYSTICKERS",
        "API_MESSAGES_GETEMOJISTICKERGROUPS",
        "API_MESSAGES_GETEMOJIURL",
        "API_MESSAGES_GETEMOJIKEYWORDS",
        "API_MESSAGES_GETEMOJIKEYWORDSDIFFERENCE",
        "API_MESSAGES_GETEMOJIKEYWORDSLANGUAGES",
        "API_LANGPACK_GETLANGPACK",
        "API_LANGPACK_GETSTRINGS",
        "API_LANGPACK_GETDIFFERENCE",
        "API_LANGPACK_GETLANGUAGES",
        "API_LANGPACK_GETLANGUAGE",
    ] {
        let catalog = methods
            .iter()
            .find(|method| method["name"] == name)
            .unwrap_or_else(|| panic!("{name} inventory entry"));
        assert_eq!(catalog["runtime_registration"], "effective_unsupported");
        assert_eq!(
            catalog["method_descriptor"]["owner"],
            "unsupported_rpc_handler"
        );
        assert_eq!(
            catalog["method_descriptor"]["implementation_status"],
            "unsupported"
        );
        assert_eq!(catalog["checklist"]["real_business_handler"], false);
    }
    let nearest_dc = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETNEARESTDC")
        .expect("nearest DC inventory entry");
    assert_eq!(nearest_dc["runtime_registration"], "effective_unsupported");
    assert_eq!(
        nearest_dc["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        nearest_dc["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let invite_text = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETINVITETEXT")
        .expect("invite text inventory entry");
    assert_eq!(invite_text["runtime_registration"], "effective_unsupported");
    assert_eq!(
        invite_text["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        invite_text["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    for name in ["API_HELP_GETCONFIG", "API_HELP_GETDCOPTIONS"] {
        let runtime_config = methods
            .iter()
            .find(|method| method["name"] == name)
            .unwrap_or_else(|| panic!("{name} inventory entry"));
        assert_eq!(
            runtime_config["runtime_registration"],
            "effective_unsupported"
        );
        assert_eq!(
            runtime_config["method_descriptor"]["owner"],
            "unsupported_rpc_handler"
        );
        assert_eq!(
            runtime_config["method_descriptor"]["implementation_status"],
            "unsupported"
        );
        assert_eq!(
            runtime_config["method_descriptor"]["auth_policy"],
            "public_bootstrap"
        );
    }
    let support_name = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETSUPPORTNAME")
        .expect("support-name inventory entry");
    assert_eq!(
        support_name["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        support_name["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        support_name["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let support = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETSUPPORT")
        .expect("support inventory entry");
    assert_eq!(support["runtime_registration"], "effective_unsupported");
    assert_eq!(
        support["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        support["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let app_config = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETAPPCONFIG")
        .expect("app-config inventory entry");
    assert_eq!(app_config["runtime_registration"], "effective_unsupported");
    assert_eq!(
        app_config["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        app_config["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let terms_update = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETTERMSOFSERVICEUPDATE")
        .expect("terms-update inventory entry");
    assert_eq!(
        terms_update["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        terms_update["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        terms_update["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let app_update = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETAPPUPDATE")
        .expect("app-update inventory entry");
    assert_eq!(app_update["runtime_registration"], "effective_unsupported");
    assert_eq!(
        app_update["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        app_update["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let deep_link_info = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETDEEPLINKINFO")
        .expect("deep-link inventory entry");
    assert_eq!(
        deep_link_info["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        deep_link_info["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        deep_link_info["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let passport_config = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETPASSPORTCONFIG")
        .expect("passport-config inventory entry");
    assert_eq!(
        passport_config["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        passport_config["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        passport_config["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let timezones = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETTIMEZONESLIST")
        .expect("timezones inventory entry");
    assert_eq!(timezones["runtime_registration"], "effective_unsupported");
    assert_eq!(
        timezones["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        timezones["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    for name in ["API_HELP_GETPEERCOLORS", "API_HELP_GETPEERPROFILECOLORS"] {
        let peer_colors = methods
            .iter()
            .find(|method| method["name"] == name)
            .unwrap_or_else(|| panic!("{name} inventory entry"));
        assert_eq!(peer_colors["runtime_registration"], "effective_unsupported");
        assert_eq!(
            peer_colors["method_descriptor"]["owner"],
            "unsupported_rpc_handler"
        );
        assert_eq!(
            peer_colors["method_descriptor"]["implementation_status"],
            "unsupported"
        );
    }
    let countries_list = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETCOUNTRIESLIST")
        .expect("countries-list inventory entry");
    assert_eq!(
        countries_list["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        countries_list["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        countries_list["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let cdn_config = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETCDNCONFIG")
        .expect("CDN config inventory entry");
    assert_eq!(cdn_config["runtime_registration"], "effective_unsupported");
    assert_eq!(
        cdn_config["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        cdn_config["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let promo_data = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETPROMODATA")
        .expect("promo-data inventory entry");
    assert_eq!(promo_data["runtime_registration"], "effective_unsupported");
    assert_eq!(
        promo_data["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        promo_data["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let recent_me_urls = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETRECENTMEURLS")
        .expect("recent-me-URLs inventory entry");
    assert_eq!(
        recent_me_urls["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        recent_me_urls["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        recent_me_urls["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    let premium_promo = methods
        .iter()
        .find(|method| method["name"] == "API_HELP_GETPREMIUMPROMO")
        .expect("Premium promo inventory entry");
    assert_eq!(
        premium_promo["runtime_registration"],
        "effective_unsupported"
    );
    assert_eq!(
        premium_promo["method_descriptor"]["owner"],
        "unsupported_rpc_handler"
    );
    assert_eq!(
        premium_promo["method_descriptor"]["implementation_status"],
        "unsupported"
    );
    for method_name in ["API_CHAT_DELETE", "API_CHAT_UPDATE_SETTINGS"] {
        let method = methods
            .iter()
            .find(|method| method["name"] == method_name)
            .unwrap_or_else(|| panic!("{method_name} inventory entry"));
        assert_eq!(method["runtime_registration"], "effective_unsupported");
        assert_eq!(
            method["method_descriptor"]["owner"],
            "unsupported_rpc_handler"
        );
        assert_eq!(
            method["method_descriptor"]["implementation_status"],
            "unsupported"
        );
        assert_eq!(method["checklist"]["real_business_handler"], false);
    }
}

#[test]
fn api_method_id_is_never_a_persisted_database_column() {
    let mut sql_files = Vec::new();
    collect_sql_files(&backend_root().join("migrations"), &mut sql_files);
    collect_sql_files(&backend_root().join("migrations-im"), &mut sql_files);
    collect_sql_files(&backend_root().join("deploy/init"), &mut sql_files);
    assert!(
        !sql_files.is_empty(),
        "database schema inventory must not be empty"
    );

    for path in sql_files {
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read SQL schema {}: {error}", path.display()));
        for (line_number, line) in contents.lines().enumerate() {
            let column_name = normalized_sql_column_name(line);
            assert!(
                !matches!(column_name.as_deref(), Some("method_id" | "api_method_id")),
                "{}:{} must not persist ApiMethodId; it is a wire routing discriminator only",
                path.display(),
                line_number + 1
            );
        }
    }

    let mut repository_files = Vec::new();
    collect_rust_files(
        &backend_root().join("src/repository"),
        &mut repository_files,
    );
    for path in repository_files {
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read repository source {}: {error}", path.display()));
        assert!(
            !contents.contains("ApiMethodId::"),
            "{} must not use ApiMethodId in a persistence implementation",
            path.display()
        );
    }
}

#[test]
fn generated_method_manifest_is_complete_and_matches_inventory() {
    let inventory: Value = serde_json::from_str(
        &fs::read_to_string(backend_root().join("docs/Backend_RPC_Stub方法清单_2026-07-14.json"))
            .expect("read generated inventory"),
    )
    .expect("parse generated inventory");
    let manifest_path = backend_root().join("config/rpc_method_manifest.json");
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(&manifest_path)
            .unwrap_or_else(|error| panic!("read {}: {error}", manifest_path.display())),
    )
    .expect("method manifest must be valid JSON");

    let inventory_methods = inventory["methods"].as_array().expect("inventory methods");
    let manifest_methods = manifest["methods"].as_array().expect("manifest methods");
    assert_eq!(manifest_methods.len(), inventory_methods.len());

    for method in manifest_methods {
        let descriptor = &method["method_descriptor"];
        assert!(method["name"].is_string());
        assert!(method["method_id"].is_i64());
        assert!(method["request_type"].is_string());
        assert!(method["response_type"].is_string());
        assert!(descriptor["owner"].is_string());
        assert!(descriptor["auth_policy"].is_string());
        assert!(descriptor["mutating"].is_boolean());
        assert!(descriptor["tenant_scoped"].is_boolean());
        assert!(descriptor["implementation_status"].is_string());
    }

    let mut inventory_ids = inventory_methods
        .iter()
        .map(|method| method["method_id"].as_i64().expect("inventory method id"))
        .collect::<Vec<_>>();
    let mut manifest_ids = manifest_methods
        .iter()
        .map(|method| method["method_id"].as_i64().expect("manifest method id"))
        .collect::<Vec<_>>();
    inventory_ids.sort();
    manifest_ids.sort();
    assert_eq!(inventory_ids, manifest_ids);
}

#[test]
fn manifest_is_compiled_into_the_gateway_build_input() {
    let build_script = read("build.rs");
    let descriptor_module = read("src/messaging/gateway/method_descriptor.rs");
    let bindings = read("src/messaging/gateway/method_registry.rs");
    let registry = read("../mp-im/src/routing/rpc_registry.rs");

    assert!(
        build_script.contains("rpc_method_manifest.json"),
        "the manifest must be a build-script input"
    );
    assert!(
        descriptor_module.contains("METHOD_DESCRIPTORS"),
        "the build output must expose typed descriptors"
    );
    assert!(
        bindings.contains("SharedMethodRegistry::new") && bindings.contains("METHOD_DESCRIPTORS"),
        "the platform must supply its generated catalog to the shared registry"
    );
    for policy in [
        "manifest wire_name mismatch",
        "manifest auth policy mismatch",
        "manifest mutating policy mismatch",
        "validate_manifest_factory_coverage",
    ] {
        assert!(
            registry.contains(policy),
            "registry must fail fast on {policy}"
        );
    }
}

#[test]
fn inventory_generator_keeps_initconnection_authenticated_and_mutating() {
    let generator = read("tools/generate_backend_rpc_stub_inventory.sh");
    let initconnection_rule = generator
        .split("def is_public_bootstrap:")
        .nth(1)
        .and_then(|section| section.split(";\n  def is_mutating:").next())
        .expect("generator must define a public bootstrap rule");
    assert!(
        !initconnection_rule.contains("API_INITCONNECTION"),
        "API_INITCONNECTION is authenticated tenant-scoped metadata, not public bootstrap"
    );

    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(backend_root().join("config/rpc_method_manifest.json"))
            .expect("read method manifest"),
    )
    .expect("method manifest must be valid JSON");
    let descriptor = manifest["methods"]
        .as_array()
        .and_then(|methods| {
            methods
                .iter()
                .find(|method| method["name"] == "API_INITCONNECTION")
        })
        .expect("initConnection manifest entry")["method_descriptor"]
        .clone();
    assert_eq!(descriptor["auth_policy"], "authenticated");
    assert_eq!(descriptor["mutating"], true);
    assert_eq!(descriptor["tenant_scoped"], true);
}

#[test]
fn initconnection_production_registration_uses_the_bounded_nested_allowlist() {
    let protocol_server = read("src/messaging/protocol_server.rs");
    let init_policy = read("../mp-im/src/protocol/init_connection.rs");

    assert!(
        protocol_server.contains("production_nested_method_policies()"),
        "production InitConnection must use the reviewed nested allowlist"
    );
    assert!(
        protocol_server
            .contains("registry.register_catalogued(\n            \"init_connection_handler\","),
        "cross-module InitConnection assembly must declare its manifest owner"
    );
    assert!(
        !protocol_server.contains("Vec::<NestedMethodPolicy>::new()"),
        "production InitConnection must not silently disable every nested query"
    );
    assert!(
        init_policy.contains("ApiMethodId::ApiMessagesGetdhconfig as i32"),
        "the production allowlist must name the authenticated read-only DH query"
    );
}

#[test]
fn production_stub_registrars_cannot_restore_soft_success_or_secret_chat_duplicates() {
    let messages = read("src/messaging/messages_stub_handlers.rs");
    let shared = read("../mp-im/src/protocol/fallback.rs");
    let message_methods = read("../mp-im/src/protocol/fallback/messages.rs");
    let (production_messages, _) = messages.split_once("#[cfg(test)]").unwrap();
    assert!(
        production_messages.contains("mp_im::protocol::fallback::register_messages(")
            && shared.contains("in messages::METHODS")
            && shared.contains("UnavailableRpcHandler::new(id, name)"),
        "Messages fallbacks must register through the shared explicit-501 owner"
    );
    assert!(
        !production_messages.contains("MessagesSoftSuccessHandler::new(")
            && !shared.contains("MessagesSoftSuccessHandler::new("),
        "messages registrar must not route production methods to soft-success"
    );
    assert!(
        message_methods.contains("ApiMethodId::ApiMessagesAcceptencryption,"),
        "Messages fallback must be the only acceptEncryption owner"
    );
    assert!(
        message_methods.contains("ApiMethodId::ApiMessagesRequestencryption,"),
        "Messages fallback must be the only requestEncryption owner"
    );

    let misc = read("src/messaging/misc_stub_handlers.rs");
    let misc_methods = read("../mp-im/src/protocol/fallback/misc.rs");
    let protocol_server = read("src/messaging/protocol_server.rs");

    assert!(
        protocol_server.contains("register_account_security_handlers("),
        "account.setAuthorizationTTL must have its production registrar"
    );
    assert!(
        !misc_methods.contains("ApiMethodId::ApiAccountSetauthorizationttl"),
        "account.setAuthorizationTTL must not retain a generic explicit-501 owner"
    );
    assert!(
        !misc.contains("struct MiscSoftSuccessHandler")
            && !shared.contains("struct MiscSoftSuccessHandler"),
        "misc soft-success implementation must not remain as dormant fallback code"
    );
    assert!(
        !misc.contains("struct HelpMethodHandler") && !shared.contains("struct HelpMethodHandler"),
        "process-local Help configuration success handler must not remain"
    );
    let misc_registrar = misc
        .split("pub fn register_misc_unsupported_handlers_except")
        .nth(1)
        .expect("selective misc registrar must exist")
        .split("#[cfg(test)]")
        .next()
        .expect("misc registrar test boundary must exist");
    assert!(
        misc_registrar.contains("mp_im::protocol::fallback::register_misc(")
            && shared.contains("in misc::METHODS"),
        "misc fallbacks must register through the shared catalog"
    );
    assert!(
        !misc_registrar.contains("MiscSoftSuccessHandler::new(")
            && !shared.contains("MiscSoftSuccessHandler::new("),
        "misc registrar must not route production methods to soft-success"
    );
    assert!(
        !misc_methods.contains("ApiMethodId::ApiMethodUnknown"),
        "API_METHOD_UNKNOWN must not be registered as a business RPC"
    );
    assert!(
        !misc_registrar.contains("is_runtime_config_method(")
            && !shared.contains("is_runtime_config_method("),
        "runtime configuration reads must not bypass the unsupported fallback"
    );
    assert!(
        shared.contains("requires_auth: descriptor.requires_auth()"),
        "misc methods must derive authentication from the generated manifest"
    );
    assert!(
        !misc_methods.contains("ApiMethodId::ApiUkAuthLogout"),
        "Misc fallback must not own the implemented tl.auth.logOut route"
    );

    let auth = read("src/messaging/auth_handlers.rs");
    let auth_registrar = auth
        .split("pub fn register_auth_handlers")
        .nth(1)
        .expect("auth registrar must exist")
        .split("#[cfg(test)]")
        .next()
        .expect("auth registrar test boundary must exist");
    assert!(
        auth_registrar.contains("ApiUkAuthLogout as i32"),
        "auth registrar must own tl.auth.logOut with the durable logout coordinator"
    );
    assert!(
        auth_registrar.contains("ApiAuthLogout as i32"),
        "auth.logout must retain its dedicated authenticated registration"
    );
    assert!(
        auth_registrar.contains("Box::new(AuthLogoutHandler::new(auth_service.clone()))")
            && auth_registrar.contains("Box::new(UkAuthLogoutHandler::new(auth_service.clone()))"),
        "both logout routes must use the host's authorization service"
    );
    let account_session = read("../mp-im/src/protocol/account_session.rs");
    let auth_logout = account_session
        .split("impl RpcHandler for AuthLogoutHandler")
        .nth(1)
        .expect("auth.logout handler must exist")
        .split("impl RpcHandler for UkAuthLogoutHandler")
        .next()
        .expect("auth.logout handler boundary must exist");
    let (before_success, _) = auth_logout
        .split_once("Ok(Vec::new())")
        .expect("auth.logout must return the standard empty success reply");
    let (_, after_binding) = before_success
        .split_once("auth_session_scope_from_context(context)?")
        .expect("auth.logout must derive its durable scope from the gateway-bound context");
    assert!(
        after_binding.contains("self.authority.logout_current(&scope)?"),
        "auth.logout must report success only after the durable coordinator completes"
    );
    let platform_logout = auth
        .split("impl SessionLogout for AuthService")
        .nth(1)
        .expect("platform logout adapter must exist")
        .split("\n}\n")
        .next()
        .expect("platform logout adapter boundary must exist");
    assert!(
        platform_logout.contains("block_on_auth(self.logout_current_session(scope))"),
        "the host adapter must persist revocation for that same session scope"
    );

    // Keep account administration fail-closed and leave retired credential routes unregistered.
    for (handler, method, registered) in [
        (
            "AuthExportAuthorizationHandler",
            "auth.exportAuthorization",
            true,
        ),
        (
            "AuthImportAuthorizationHandler",
            "auth.importAuthorization",
            false,
        ),
        ("AuthCheckPasswordHandler", "auth.checkPassword", false),
        (
            "AuthRequestPasswordRecoveryHandler",
            "auth.requestPasswordRecovery",
            false,
        ),
        ("AuthRecoverPasswordHandler", "auth.recoverPassword", false),
        (
            "AuthResetAuthorizationsHandler",
            "auth.resetAuthorizations",
            true,
        ),
    ] {
        assert_eq!(
            auth_registrar.contains(&format!("Box::new({handler}::new())")),
            registered,
            "registration for {method} must follow the platform auth surface"
        );
        let handler_body = auth
            .split(&format!("struct {handler}"))
            .nth(1)
            .unwrap_or_else(|| panic!("{handler} must exist"))
            .split("struct ")
            .next()
            .expect("handler body must have a following boundary");
        assert!(
            handler_body.contains("code: 501") || handler_body.contains("account_security_dependencies_pending"),
            "{handler} must return explicit 501 while {method} lacks durable account-security dependencies"
        );
    }
    for retired_success_marker in [
        "auth-export:",
        "m***@im.local",
        "ExportedAuthorizationTicket",
        "AuthResetAuthorizationsResponse { result: true }",
    ] {
        assert!(
            !auth.contains(retired_success_marker),
            "account-security fake-success marker {retired_success_marker} must not return"
        );
    }

    let http_auth = read("src/api/auth.rs");
    let http_logout = http_auth
        .split("pub async fn logout")
        .nth(1)
        .expect("HTTP logout handler must exist")
        .split("/// GET /api/v1/auth/codes")
        .next()
        .expect("HTTP logout handler boundary must exist");
    assert!(
        http_logout.contains("auth_session_scope_from_authenticated_session")
            && http_logout.contains("logout_current_session"),
        "HTTP logout must use only middleware-bound scope and the durable coordinator"
    );

    let tl_logout = account_session
        .split("impl RpcHandler for UkAuthLogoutHandler")
        .nth(1)
        .expect("TL logout handler must exist")
        .split("pub struct AccountSetAuthorizationTtlHandler")
        .next()
        .expect("TL logout handler boundary must exist");

    for (surface, source) in [
        ("HTTP logout", http_logout),
        ("auth.logout", auth_logout),
        ("tl.auth.logOut", tl_logout),
        ("platform logout adapter", platform_logout),
    ] {
        for forbidden in [
            "revoke_current_session_with_outbox",
            "revoke_user",
            "disconnect_connection_by_id",
            "app_id: 0",
            "app_id = 0",
            "app_id:0",
            "app_id=0",
        ] {
            assert!(
                !source.contains(forbidden),
                "{surface} must not use {forbidden} before the scoped logout acceptance gates are complete"
            );
        }
    }
    let (before_tl_ack, tl_ack) = tl_logout
        .split_once("Ok(AuthLogOutResponse")
        .expect("tl.auth.logOut must return its typed acknowledgement");
    let (_, after_tl_binding) = before_tl_ack
        .split_once("auth_session_scope_from_context(context)?")
        .expect("tl.auth.logOut must derive its durable scope from the gateway-bound context");
    assert!(
        after_tl_binding.contains("self.authority.logout_current(&scope)?")
            && tl_ack.contains("auth_logged_out::Kind::AuthLoggedOut"),
        "tl.auth.logOut must return a typed acknowledgement after revoking the session"
    );

    assert!(
        !backend_root()
            .join("src/messaging/account_handlers.rs")
            .is_file(),
        "the account-report shim must remain retired with its last secret-chat caller"
    );

    let protocol_server = read("src/messaging/protocol_server.rs");
    for registrar in [
        "register_legacy_secret_chat_handlers",
        "register_e2ee_handlers",
    ] {
        assert!(
            !protocol_server.contains(registrar),
            "{registrar} must remain retired in the platform registry"
        );
    }
}

#[test]
fn device_token_public_acceptance_covers_each_supported_runtime() {
    let evidence: Value = serde_json::from_str(&read("config/rpc_acceptance_evidence.json"))
        .expect("RPC acceptance evidence must be valid JSON");
    let acceptance = &evidence["platform"]["im_device_token"];
    assert_eq!(
        acceptance["methods"],
        serde_json::json!(["API_ACCOUNT_REGISTERDEVICE", "API_ACCOUNT_UNREGISTERDEVICE"]),
        "the platform gate must cover both push-token methods"
    );
    let gates = acceptance["gates"]
        .as_object()
        .expect("the platform device-token gate must declare verification targets");
    assert_eq!(
        gates
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        ["postgresql", "scylladb", "native_sdk", "wasm_sdk"]
            .into_iter()
            .collect(),
        "verify PostgreSQL, ScyllaDB, Native SDK and WASM runtime"
    );
    let root = backend_root().join("../..");
    for (gate, record) in gates {
        let detail = match record["status"].as_str() {
            Some("passed") => "verification",
            Some("pending") => "reason",
            _ => panic!("{gate} must have a passed or pending status"),
        };
        assert!(record[detail]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty()));
        let source = record["source"].as_str().expect("evidence source path");
        assert!(
            root.join(source).is_file(),
            "missing {gate} source {source}"
        );
    }
}

#[test]
fn device_token_rpcs_follow_platform_public_acceptance() {
    let inventory: Value = serde_json::from_str(
        &fs::read_to_string(backend_root().join("docs/Backend_RPC_Stub方法清单_2026-07-14.json"))
            .expect("read generated inventory"),
    )
    .expect("stub inventory must be valid JSON");
    let methods = inventory["methods"].as_array().expect("inventory methods");
    let enabled = device_token_public_gate_passed();

    for method_name in ["API_ACCOUNT_REGISTERDEVICE", "API_ACCOUNT_UNREGISTERDEVICE"] {
        let method = methods
            .iter()
            .find(|method| method["name"] == method_name)
            .unwrap_or_else(|| panic!("{method_name} inventory entry"));
        assert_eq!(
            method["runtime_registration"],
            if enabled {
                "implemented_handler"
            } else {
                "effective_unsupported"
            }
        );
        assert_eq!(
            method["method_descriptor"]["owner"],
            if enabled {
                "device_token_handlers"
            } else {
                "unsupported_rpc_handler"
            }
        );
        assert_eq!(
            method["method_descriptor"]["implementation_status"],
            if enabled {
                "implemented"
            } else {
                "unsupported"
            }
        );
        assert_eq!(method["checklist"]["real_business_handler"], enabled);
        assert_eq!(
            method["checklist"]["repository_side_effect_verified"],
            enabled
        );
        assert_eq!(method["checklist"]["native_sdk_verified"], enabled);
        assert_eq!(method["checklist"]["wasm_sdk_verified"], enabled);
        assert_eq!(
            method["checklist"]["six_native_database_backends_verified"],
            false
        );
    }

    let misc_methods = read("../mp-im/src/protocol/fallback/misc.rs");
    for method in [
        "ApiMethodId::ApiAccountRegisterdevice,",
        "ApiMethodId::ApiAccountUnregisterdevice,",
    ] {
        assert!(
            misc_methods.contains(method),
            "{method} must remain available to the explicit unsupported fallback"
        );
    }
    let shared = read("../mp-im/src/protocol/fallback.rs");
    assert!(
        shared.contains("if skipped.contains(&id)")
            && shared.contains("descriptor.status == ImplementationStatus::Unsupported"),
        "device-token fallback must support conditional ownership without a duplicate list"
    );
    let misc = read("src/messaging/misc_stub_handlers.rs");
    let misc_registrar = misc
        .split_once("pub fn register_misc_unsupported_handlers_except")
        .expect("selective misc registrar must exist")
        .1
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    assert!(
        misc_registrar.contains("mp_im::protocol::fallback::register_misc(")
            && misc_registrar.contains("\n        skipped_method_ids,\n"),
        "the host adapter must pass the native owner's method IDs to the shared registry"
    );

    let protocol_server = read("src/messaging/protocol_server.rs");
    let gateway_registration = protocol_server
        .split_once("let device_token_method_ids = ")
        .expect("gateway must preserve the public registrar's method IDs")
        .1
        .split_once("register_file_handlers(")
        .expect("device-token fallback must precede file handler registration")
        .0;
    assert!(
        gateway_registration.starts_with("register_public_device_token_handlers("),
        "the public gateway must use the catalogued device-token registrar"
    );
    assert!(
        gateway_registration.contains(
            "register_misc_unsupported_handlers_except(&mut registry, device_token_method_ids);"
        ),
        "the fallback must skip the public registrar's method IDs"
    );
}

/// Reads the four terminal gates controlling public device-token registration.
fn device_token_public_gate_passed() -> bool {
    let evidence: Value = serde_json::from_str(&read("config/rpc_acceptance_evidence.json"))
        .expect("RPC acceptance evidence must be valid JSON");
    let gates = &evidence["platform"]["im_device_token"]["gates"];
    ["postgresql", "scylladb", "native_sdk", "wasm_sdk"]
        .into_iter()
        .all(|gate| gates[gate]["status"] == "passed")
}

#[test]
fn registry_duplicate_owner_is_a_startup_failure() {
    let registry = read("../mp-im/src/routing/rpc_registry.rs");
    assert!(
        registry.contains("duplicate rpc handler registration:"),
        "registry must expose duplicate owner diagnostics"
    );
    assert!(
        registry.contains("existing_owner={}"),
        "duplicate diagnostics must identify the existing owner"
    );
    assert!(
        registry.contains("incoming_owner={}"),
        "duplicate diagnostics must identify the incoming owner"
    );
}

#[test]
fn generated_inventory_preserves_the_fixed_remediation_baseline() {
    let inventory: Value = serde_json::from_str(
        &fs::read_to_string(backend_root().join("docs/Backend_RPC_Stub方法清单_2026-07-14.json"))
            .expect("read generated inventory"),
    )
    .expect("parse generated inventory");
    let baseline: Value = serde_json::from_str(
        &fs::read_to_string(backend_root().join("config/rpc_stub_remediation_baseline.json"))
            .expect("read remediation baseline"),
    )
    .expect("parse remediation baseline");

    let mut inventory_names = inventory["methods"]
        .as_array()
        .expect("inventory methods")
        .iter()
        .map(|method| method["name"].as_str().expect("inventory name").to_string())
        .collect::<Vec<_>>();
    let mut baseline_names = baseline["methods"]
        .as_array()
        .expect("baseline methods")
        .iter()
        .map(|method| method["name"].as_str().expect("baseline name").to_string())
        .collect::<Vec<_>>();
    inventory_names.sort();
    baseline_names.sort();
    assert_eq!(inventory_names, baseline_names);
}
#[test]
fn rpc_stub_inventory_does_not_treat_initconnection_as_generic_501_stub() {
    use mp_server::messaging::gateway::audit::GatewayAuditLogger;
    use mp_server::messaging::gateway::method_registry::MethodRegistry;
    use mp_server::messaging::gateway::rate_limiter::{RateLimitConfig, RateLimiter};
    use mp_server::messaging::misc_stub_handlers::register_misc_unsupported_handlers;
    use mp_server::protocol::ApiMethodId;
    use std::sync::Arc;

    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_misc_unsupported_handlers(&mut registry);

    assert!(
        !registry
            .method_ids()
            .contains(&(ApiMethodId::ApiInitconnection as i32)),
        "ApiInitconnection must be registered by the live handler, not the generic 501 stub list"
    );
}
