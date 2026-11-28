use std::num::NonZeroU16;

use chrono::{DateTime, Utc};
use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use super::{
    events::AnalyticsEventFields, AnalyticsError, AnalyticsOutboxEvent, AnalyticsUpdateFailure,
    MiniAppAnalyticsKind,
};

/// A typed analytics record ready to be persisted by an outbox sink.
#[derive(Clone)]
pub struct NormalizedAnalyticsEvent {
    pub outbox_id: i64,
    pub tenant_id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub retention_days: NonZeroU16,
    pub(super) fields: AnalyticsEventFields,
}

impl NormalizedAnalyticsEvent {
    /// Decodes one outbox row using only fields allowed by the analytics event catalog.
    pub fn from_outbox_payload(
        outbox_id: i64,
        tenant_id: Uuid,
        timestamp: DateTime<Utc>,
        retention_days: NonZeroU16,
        name: &str,
        payload: Value,
    ) -> Result<Self, AnalyticsError> {
        let event: CatalogEvent =
            serde_json::from_value(json!({"event": name, "payload": payload}))
                .map_err(|_| invalid_payload())?;
        let fields = event.fields()?;
        if outbox_id <= 0
            || fields.version_code.is_some_and(|version| version < 0)
            || fields
                .target_version_code
                .is_some_and(|version| version < 0)
        {
            return Err(invalid_payload());
        }
        Ok(Self {
            outbox_id,
            tenant_id,
            timestamp,
            retention_days,
            fields,
        })
    }

    /// Returns the validated event name from the catalog.
    pub fn event_type(&self) -> &'static str {
        self.fields.name
    }
}

impl From<&AnalyticsOutboxEvent> for NormalizedAnalyticsEvent {
    /// Converts the typed mini-app entry point into the common storage record.
    fn from(event: &AnalyticsOutboxEvent) -> Self {
        let fields = DeviceDimensions {
            app_id: event.app_id,
            host_app_id: event.host_app_id,
            version_code: event.version_code,
            device_hash: event.device_hash,
        }
        .fields(event.kind.fields());
        Self {
            outbox_id: event.outbox_id,
            tenant_id: event.tenant_id,
            timestamp: event.timestamp,
            retention_days: event.retention_days,
            fields,
        }
    }
}

/// Approved event catalog and the only fields allowed into analytics storage.
#[derive(Deserialize)]
#[serde(tag = "event", content = "payload")]
enum CatalogEvent {
    MiniAppLaunch {
        #[serde(flatten)]
        device: DeviceDimensions,
        scene: Option<u16>,
        locale: Option<String>,
        sdk: Option<String>,
        dimina: Option<String>,
        os: Option<String>,
    },
    UpdateCheck(DeviceDimensions),
    UpdateDownloaded {
        #[serde(flatten)]
        device: DeviceDimensions,
        target_version_code: i64,
        duration_ms: Option<u64>,
    },
    UpdateApplied {
        #[serde(flatten)]
        device: DeviceDimensions,
        target_version_code: i64,
    },
    UpdateFailed {
        #[serde(flatten)]
        device: DeviceDimensions,
        target_version_code: i64,
        reason: AnalyticsUpdateFailure,
    },
    ReviewSubmitted {
        app_id: Uuid,
        version_id: Uuid,
        stage: ReviewStage,
    },
    ReviewDecided {
        app_id: Uuid,
        version_id: Uuid,
        stage: ReviewStage,
        decision: ReviewDecision,
        duration_secs: u64,
    },
    ReleaseCreated {
        app_id: Uuid,
        version_code: i64,
        ratio: u8,
    },
    ReleaseRollout {
        app_id: Uuid,
        version_code: i64,
        ratio: u8,
    },
    ReleaseRolledBack {
        app_id: Uuid,
        version_code: i64,
        ratio: Option<u8>,
    },
    ListingChanged {
        app_id: Uuid,
        version_code: Option<i64>,
        listing: Listing,
    },
    VersionUploaded {
        app_id: Uuid,
        size: u64,
    },
    VersionValidated {
        app_id: Uuid,
        result: ScanResult,
    },
    ConsentGranted {
        app_id: Uuid,
        scopes_count: u16,
    },
    TokenIssued {
        app_id: Uuid,
        grant: Grant,
        scopes_count: Option<u16>,
    },
    ConsoleLogin {
        aud: ConsoleAudience,
        #[serde(deserialize_with = "decode_hash")]
        uid_hash: [u8; 32],
    },
    ImMessageSent {
        app_id: Uuid,
        kind: ImMessageKind,
    },
    TenantCreated {
        #[serde(alias = "plan_id")]
        plan: Uuid,
    },
    OrgCreated {
        org_id: Uuid,
    },
    MemberJoined {
        org_id: Uuid,
        role: OrganizationRole,
    },
}

/// Required device identity dimensions for launch and update events.
#[derive(Deserialize)]
struct DeviceDimensions {
    app_id: Uuid,
    host_app_id: Uuid,
    version_code: i64,
    #[serde(deserialize_with = "decode_hash")]
    device_hash: [u8; 32],
}

impl DeviceDimensions {
    /// Adds the shared dimensions to the launch or update columns.
    fn fields(self, event: AnalyticsEventFields) -> AnalyticsEventFields {
        AnalyticsEventFields {
            app_id: Some(self.app_id),
            host_app_id: Some(self.host_app_id),
            version_code: Some(self.version_code),
            device_hash: Some(self.device_hash),
            ..event
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReviewStage {
    Tenant,
    Platform,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReviewDecision {
    #[serde(alias = "approved")]
    Approve,
    #[serde(alias = "rejected")]
    Reject,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Listing {
    Unlisted,
    Listed,
    Delisted,
    TenantOffline,
    PlatformOffline,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ScanResult {
    Pass,
    Warn,
    Fail,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Grant {
    AuthorizationCode,
    RefreshToken,
    ClientCredentials,
}

#[derive(Deserialize, Serialize)]
enum ConsoleAudience {
    #[serde(rename = "mp-dev")]
    Developer,
    #[serde(rename = "mp-tenant")]
    Tenant,
    #[serde(rename = "mp-ops")]
    Operations,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ImMessageKind {
    Support,
    Notify,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum OrganizationRole {
    Owner,
    Admin,
    Editor,
    Viewer,
}

impl CatalogEvent {
    /// Projects typed fields into columns and a payload assembled from allow-listed values.
    fn fields(self) -> Result<AnalyticsEventFields, AnalyticsError> {
        use MiniAppAnalyticsKind as MiniApp;
        let fields = match self {
            Self::MiniAppLaunch {
                device,
                scene,
                locale,
                sdk,
                dimina,
                os,
            } => {
                let mut fields = device.fields(MiniApp::Launch { scene }.fields());
                fields.locale = locale.filter(|tag| valid_locale_tag(tag));
                let sdk = sdk.as_deref().and_then(version_core);
                let dimina = dimina.as_deref().and_then(version_core);
                let os = os.as_deref().and_then(normalized_os);
                if sdk.is_some() || dimina.is_some() || os.is_some() {
                    fields.payload =
                        Some(json!({"sdk": sdk, "dimina": dimina, "os": os}).to_string());
                }
                fields
            }
            Self::UpdateCheck(device) => device.fields(MiniApp::UpdateCheck.fields()),
            Self::UpdateDownloaded {
                device,
                target_version_code,
                duration_ms,
            } => device.fields(AnalyticsEventFields {
                name: "UpdateDownloaded",
                target_version_code: Some(target_version_code),
                payload: duration_ms.map(|ms| json!({"duration_ms": ms}).to_string()),
                ..Default::default()
            }),
            Self::UpdateApplied {
                device,
                target_version_code,
            } => device.fields(
                MiniApp::UpdateApplied {
                    target_version_code,
                }
                .fields(),
            ),
            Self::UpdateFailed {
                device,
                target_version_code,
                reason,
            } => device.fields(
                MiniApp::UpdateFailed {
                    target_version_code,
                    reason,
                }
                .fields(),
            ),
            Self::ReviewSubmitted {
                app_id,
                version_id,
                stage,
            } => platform_fields(
                "ReviewSubmitted",
                Some(app_id),
                json!({"version_id": version_id, "stage": stage}),
            ),
            Self::ReviewDecided {
                app_id,
                version_id,
                stage,
                decision,
                duration_secs,
            } => platform_fields(
                "ReviewDecided",
                Some(app_id),
                json!({"version_id":version_id, "stage":stage, "decision":decision, "duration_secs":duration_secs}),
            ),
            Self::ReleaseCreated {
                app_id,
                version_code,
                ratio,
            } => release_fields("ReleaseCreated", app_id, version_code, Some(ratio))?,
            Self::ReleaseRollout {
                app_id,
                version_code,
                ratio,
            } => release_fields("ReleaseRollout", app_id, version_code, Some(ratio))?,
            Self::ReleaseRolledBack {
                app_id,
                version_code,
                ratio,
            } => release_fields("ReleaseRolledBack", app_id, version_code, ratio)?,
            Self::ListingChanged {
                app_id,
                version_code,
                listing,
            } => AnalyticsEventFields {
                version_code,
                ..platform_fields("ListingChanged", Some(app_id), json!({"listing": listing}))
            },
            Self::VersionUploaded { app_id, size } => {
                platform_fields("VersionUploaded", Some(app_id), json!({"size": size}))
            }
            Self::VersionValidated { app_id, result } => {
                platform_fields("VersionValidated", Some(app_id), json!({"result": result}))
            }
            Self::ConsentGranted {
                app_id,
                scopes_count,
            } => platform_fields(
                "ConsentGranted",
                Some(app_id),
                json!({"scopes_count": scopes_count}),
            ),
            Self::TokenIssued {
                app_id,
                grant,
                scopes_count,
            } => platform_fields(
                "TokenIssued",
                Some(app_id),
                json!({"grant": grant, "scopes_count": scopes_count}),
            ),
            Self::ConsoleLogin { aud, uid_hash } => platform_fields(
                "ConsoleLogin",
                None,
                json!({"aud": aud, "uid_hash": hex::encode(uid_hash)}),
            ),
            Self::ImMessageSent { app_id, kind } => {
                platform_fields("ImMessageSent", Some(app_id), json!({"kind": kind}))
            }
            Self::TenantCreated { plan } => {
                platform_fields("TenantCreated", None, json!({"plan": plan}))
            }
            Self::OrgCreated { org_id } => {
                platform_fields("OrgCreated", None, json!({"org_id": org_id}))
            }
            Self::MemberJoined { org_id, role } => platform_fields(
                "MemberJoined",
                None,
                json!({"org_id": org_id, "role": role}),
            ),
        };
        Ok(fields)
    }
}

/// Assembles a non-device event from a fixed name and catalog fields.
fn platform_fields(
    name: &'static str,
    app_id: Option<Uuid>,
    payload: Value,
) -> AnalyticsEventFields {
    AnalyticsEventFields {
        name,
        app_id,
        payload: Some(payload.to_string()),
        ..AnalyticsEventFields::default()
    }
}

/// Writes release metadata only after validating the rollout percentage.
fn release_fields(
    name: &'static str,
    app_id: Uuid,
    version_code: i64,
    ratio: Option<u8>,
) -> Result<AnalyticsEventFields, AnalyticsError> {
    if ratio.is_some_and(|ratio| ratio > 100) {
        return Err(invalid_payload());
    }
    Ok(AnalyticsEventFields {
        version_code: Some(version_code),
        ..platform_fields(name, Some(app_id), json!({"ratio": ratio}))
    })
}

/// Parses a 32-byte analytics digest from its hexadecimal representation.
fn decode_hash<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
    let encoded = String::deserialize(deserializer)?;
    let mut bytes = [0; 32];
    hex::decode_to_slice(encoded, &mut bytes)
        .map_err(|_| de::Error::custom("invalid analytics digest"))?;
    Ok(bytes)
}

/// Checks a bounded locale's language, script and region shape.
fn valid_locale_tag(tag: &str) -> bool {
    let alphabetic = |part: &str| part.bytes().all(|byte| byte.is_ascii_alphabetic());
    let mut parts = tag.split('-');
    if !parts
        .next()
        .is_some_and(|lang| matches!(lang.len(), 2 | 3) && alphabetic(lang))
    {
        return false;
    }
    let mut region = parts.next();
    if region.is_some_and(|script| script.len() == 4 && alphabetic(script)) {
        region = parts.next();
    }
    region.is_none_or(|region| {
        (region.len() == 2 && alphabetic(region))
            || (region.len() == 3 && region.bytes().all(|byte| byte.is_ascii_digit()))
    }) && parts.next().is_none()
}

/// Drops unstructured build or pre-release labels while preserving the SDK version core.
fn version_core(version: &str) -> Option<&str> {
    let core = version.split(['-', '+']).next()?;
    let parts = core.split('.');
    let count = parts.clone().count();
    ((2..=4).contains(&count)
        && parts.clone().all(|part| {
            !part.is_empty() && part.len() <= 6 && part.bytes().all(|byte| byte.is_ascii_digit())
        }))
    .then_some(core)
}

/// Maps recognized runtime OS names to the catalog labels.
fn normalized_os(os: &str) -> Option<&'static str> {
    match os.to_ascii_lowercase().as_str() {
        "android" => Some("android"),
        "ios" => Some("ios"),
        "web" => Some("web"),
        "harmony" | "harmonyos" => Some("harmony"),
        _ => None,
    }
}

/// Keeps only catalog-approved launch metadata before it enters the outbox.
pub(crate) fn dist_event_metadata(
    scene: &str,
    locale: &str,
    sdk: &str,
    dimina: &str,
    os: &str,
) -> Value {
    json!({
        "scene": scene.parse::<u16>().ok(),
        "locale": valid_locale_tag(locale).then_some(locale),
        "sdk": version_core(sdk),
        "dimina": version_core(dimina),
        "os": normalized_os(os),
    })
}

/// Gives callers a poison-row error with no untrusted values in the message.
fn invalid_payload() -> AnalyticsError {
    AnalyticsError::Write("invalid analytics outbox event name or payload".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolves one fixture row without exposing raw event values in errors.
    fn decode(name: &str, payload: Value) -> Result<NormalizedAnalyticsEvent, AnalyticsError> {
        NormalizedAnalyticsEvent::from_outbox_payload(
            1,
            Uuid::from_u128(1),
            Utc::now(),
            7.try_into().unwrap(),
            name,
            payload,
        )
    }

    /// All non-device business variants keep only typed dimensions.
    #[test]
    fn normalizes_every_platform_event_type() {
        let id = Uuid::from_u128(33);
        let cases = [
            (
                "ReviewSubmitted",
                json!({"app_id":id,"version_id":id,"stage":"tenant"}),
            ),
            (
                "ReviewDecided",
                json!({"app_id":id,"version_id":id,"stage":"platform","decision":"approved","duration_secs":12}),
            ),
            (
                "ReleaseCreated",
                json!({"app_id":id,"version_code":2,"ratio":10}),
            ),
            (
                "ReleaseRollout",
                json!({"app_id":id,"version_code":2,"ratio":100}),
            ),
            ("ReleaseRolledBack", json!({"app_id":id,"version_code":1})),
            (
                "ListingChanged",
                json!({"app_id":id,"listing":"tenant_offline"}),
            ),
            ("VersionUploaded", json!({"app_id":id,"size":4096})),
            ("VersionValidated", json!({"app_id":id,"result":"warn"})),
            ("ConsentGranted", json!({"app_id":id,"scopes_count":2})),
            (
                "TokenIssued",
                json!({"app_id":id,"grant":"refresh_token","scopes_count":2}),
            ),
            ("ImMessageSent", json!({"app_id":id,"kind":"support"})),
            ("TenantCreated", json!({"plan_id":id})),
            ("OrgCreated", json!({"org_id":id})),
            ("MemberJoined", json!({"org_id":id,"role":"viewer"})),
        ];
        for (name, mut payload) in cases {
            let app_id = payload.get("app_id").map(|_| id);
            payload["user_id"] = json!("MP_SENTINEL_RAW");
            let row = decode(name, payload).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(row.event_type(), name);
            assert_eq!(row.fields.app_id, app_id);
            assert!(row.fields.device_hash.is_none());
            assert!(
                !row.fields.payload.unwrap().contains("MP_SENTINEL"),
                "{name}"
            );
        }
    }

    /// Launch/update variants keep version and device dimensions with bounded metadata.
    #[test]
    fn normalizes_sdk_events_and_bounds_optional_metadata() {
        let id = Uuid::from_u128(1);
        let decode_device = |name, mut extra: Value| {
            extra["host_app_id"] = json!(id);
            extra["app_id"] = json!(id);
            extra["version_code"] = json!(5);
            extra["device_hash"] = json!("ab".repeat(32));
            decode(name, extra)
        };
        let launch = decode_device(
            "MiniAppLaunch",
            json!({"scene":7,"locale":"zh-Hans-CN",
            "sdk":"1.2.3+MP_SENTINEL","dimina":"MP_SENTINEL","os":"iOS","openid":"MP_SENTINEL"}),
        )
        .unwrap();
        assert_eq!(launch.fields.device_hash, Some([0xab; 32]));
        assert_eq!(launch.fields.scene, Some(7));
        assert_eq!(launch.fields.locale.as_deref(), Some("zh-Hans-CN"));
        assert_eq!(
            serde_json::from_str::<Value>(&launch.fields.payload.unwrap()).unwrap(),
            json!({"sdk":"1.2.3","dimina":null,"os":"ios"})
        );
        assert_eq!(
            decode_device("UpdateCheck", json!({}))
                .unwrap()
                .fields
                .version_code,
            Some(5)
        );
        let download = decode_device(
            "UpdateDownloaded",
            json!({"target_version_code":6,"duration_ms":120}),
        )
        .unwrap();
        assert_eq!(download.fields.target_version_code, Some(6));
        assert_eq!(
            serde_json::from_str::<Value>(&download.fields.payload.unwrap()).unwrap(),
            json!({"duration_ms":120})
        );
        assert_eq!(
            decode_device("UpdateApplied", json!({"target_version_code":6}))
                .unwrap()
                .fields
                .target_version_code,
            Some(6)
        );
        assert_eq!(
            decode_device(
                "UpdateFailed",
                json!({"target_version_code":6,"reason":"sha_mismatch"})
            )
            .unwrap()
            .fields
            .reason,
            Some("sha_mismatch")
        );
        assert!(decode_device("UpdateApplied", json!({"target_version_code":-1})).is_err());
    }

    /// Invalid digests, enums and event names produce errors without raw inputs.
    #[test]
    fn malformed_catalog_payloads_are_rejected_with_sanitized_errors() {
        for (name, payload) in [
            ("MP_SENTINEL_EVENT", json!({})),
            (
                "ConsoleLogin",
                json!({"aud":"mp-dev","uid_hash":"MP_SENTINEL_BAD_HASH"}),
            ),
            (
                "ConsoleLogin",
                json!({"aud":"MP_SENTINEL_AUD","uid_hash":"ab".repeat(32)}),
            ),
            (
                "ReleaseCreated",
                json!({"app_id":Uuid::from_u128(1),"version_code":1,"ratio":101}),
            ),
        ] {
            let Err(error) = decode(name, payload) else {
                panic!("invalid payload was accepted")
            };
            assert!(matches!(error, AnalyticsError::Write(_)));
            assert!(!error.to_string().contains("MP_SENTINEL"));
        }
    }

    /// Console login records contain an approved hash and never copy a raw user ID.
    #[test]
    fn normalizes_console_login_without_copying_raw_identifiers() {
        let hash = "ab".repeat(32);
        let row = NormalizedAnalyticsEvent::from_outbox_payload(
            1, Uuid::from_u128(1), Utc::now(), 7.try_into().unwrap(), "ConsoleLogin",
            serde_json::json!({"aud":"mp-dev", "uid_hash":hash, "uid":"MP_SENTINEL_RAW_ID", "ip":"MP_SENTINEL_IP"}),
        ).unwrap();
        assert_eq!(row.fields.name, "ConsoleLogin");
        let metadata =
            serde_json::from_str::<Value>(row.fields.payload.as_deref().unwrap()).unwrap();
        assert_eq!(
            metadata,
            serde_json::json!({"aud":"mp-dev", "uid_hash":hash})
        );
    }
}
