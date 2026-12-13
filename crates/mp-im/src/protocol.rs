//! Wire2 gateway state shared by server hosts.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{Arc, OnceLock};

use im_protocol::protocol::ApiMethodId;
use im_protocol::server::session_auth::{
    AuthenticatedIdentity, SessionAuthenticator, SharedResumeStore, Wire2SessionAuth,
};
use im_protocol::server::ServerKeyManager;
use im_protocol::wire2::control::{
    error_code, ClientOffer, ServerAccept, Status, BASIC_GROUP_DIALOGS_V1, MESSAGE_ENVELOPE_V2,
};
use im_protocol::wire2::{prologue::Prologue, AcceptPolicy, DefaultAcceptPolicy, WireResult};
use im_protocol::{ProtocolError, ProtocolResult};
use uuid::Uuid;

pub mod account_methods;
pub mod account_session;
#[cfg(feature = "gateway-bin")]
pub mod attachment_file;
pub mod auth_scope;
pub mod connection;
pub mod contacts;
pub mod delivery_ack;
#[cfg(feature = "postgres")]
pub mod device_profile_postgres;
pub mod dh_config;
pub mod dialog_methods;
pub mod emoji_reactions;
pub mod encrypted_file;
pub mod fallback;
pub mod file_access;
pub mod file_gateway;
pub mod file_metadata;
pub mod file_multipart;
pub mod file_transfer;
#[cfg(feature = "postgres")]
pub mod group_admin;
#[cfg(feature = "postgres")]
pub mod group_create;
#[cfg(feature = "postgres")]
mod group_info;
#[cfg(feature = "postgres")]
pub mod group_invite;
#[cfg(feature = "postgres")]
pub mod group_read;
#[cfg(feature = "postgres")]
pub mod group_remove;
#[cfg(feature = "postgres")]
mod group_write;
#[cfg(any(feature = "postgres", feature = "scylla-backend"))]
pub mod id_allocator;
pub mod init_connection;
pub mod legacy_account;
pub mod legacy_auth;
pub mod legacy_chat;
pub mod legacy_photo;
pub mod legacy_upload;
pub mod message_mutations;
pub mod message_queries;
#[cfg(feature = "postgres")]
pub mod platform_auth;
#[cfg(feature = "postgres")]
mod postgres_resume;
pub mod privacy;
pub mod read_state;
pub mod rpc;
pub mod storage;
pub mod typing;
#[cfg(feature = "postgres")]
pub mod user_discovery;
pub mod user_profile;
#[cfg(feature = "postgres")]
pub use postgres_resume::PostgresResumeStore;
#[cfg(feature = "websocket")]
pub mod websocket;

/// Encodes a compatibility rejection for a mutation with no scoped state implementation.
pub fn user_state_mutation_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} user state mutation is not implemented"),
    }
}

/// Encodes a compatibility rejection for a query with no scoped state implementation.
pub fn user_state_query_pending(method: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 501,
        message: format!("{method} user state query is not implemented"),
    }
}

/// Maps an opaque legacy identifier into the existing nonnegative 63-bit wire range.
pub fn legacy_numeric_id(input: &str) -> i64 {
    let mut hasher = DefaultHasher::new();
    input.hash(&mut hasher);
    (hasher.finish() & i64::MAX as u64) as i64
}

/// Wire IDs retired by the platform. Both gateway modes reject them before authorization.
pub const RETIRED_UPSTREAM_METHODS: &[u32] = &[
    ApiMethodId::ApiAuthRegister as i32 as u32, // auth.register
    ApiMethodId::ApiAuthLogin as i32 as u32,    // auth.login
    ApiMethodId::ApiAuthImportauthorization as i32 as u32, // auth.importAuthorization
    ApiMethodId::ApiAuthBindtempauthkey as i32 as u32, // auth.bindTempAuthKey
    ApiMethodId::ApiAuthImportbotauthorization as i32 as u32, // auth.importBotAuthorization
    ApiMethodId::ApiAuthExportlogintoken as i32 as u32, // auth.exportLoginToken
    ApiMethodId::ApiAuthImportlogintoken as i32 as u32, // auth.importLoginToken
    ApiMethodId::ApiAuthAcceptlogintoken as i32 as u32, // auth.acceptLoginToken
    ApiMethodId::ApiAuthCheckrecoverypassword as i32 as u32, // auth.checkRecoveryPassword
    ApiMethodId::ApiAuthImportwebtokenauthorization as i32 as u32, // auth.importWebTokenAuthorization
    ApiMethodId::ApiAuthInitpasskeylogin as i32 as u32,            // auth.initPasskeyLogin
    ApiMethodId::ApiAuthFinishpasskeylogin as i32 as u32,          // auth.finishPasskeyLogin
    ApiMethodId::ApiAuthSendcode as i32 as u32,                    // auth.sendCode
    ApiMethodId::ApiAuthResendcode as i32 as u32,                  // auth.resendCode
    ApiMethodId::ApiAuthCancelcode as i32 as u32,                  // auth.cancelCode
    ApiMethodId::ApiAuthSignin as i32 as u32,                      // auth.signIn
    ApiMethodId::ApiAuthSignup as i32 as u32,                      // auth.signUp
    ApiMethodId::ApiAuthRefreshToken as i32 as u32,                // auth.refreshToken
    ApiMethodId::ApiAuthCheckpassword as i32 as u32,               // auth.checkPassword
    ApiMethodId::ApiAuthRequestpasswordrecovery as i32 as u32,     // auth.requestPasswordRecovery
    ApiMethodId::ApiAuthRecoverpassword as i32 as u32,             // auth.recoverPassword
    ApiMethodId::ApiAuthRequestfirebasesms as i32 as u32,          // auth.requestFirebaseSms
    ApiMethodId::ApiAuthResetloginemail as i32 as u32,             // auth.resetLoginEmail
    ApiMethodId::ApiAuthReportmissingcode as i32 as u32,           // auth.reportMissingCode
    ApiMethodId::ApiAuthCheckpaidauth as i32 as u32,               // auth.checkPaidAuth
    ApiMethodId::ApiAuthDroptempauthkeys as i32 as u32,            // auth.dropTempAuthKeys
    ApiMethodId::ApiAuthVerifyDevice as i32 as u32,                // auth.verifyDevice
    // The original group-session method range, kept reserved for existing clients.
    500,
    501,
    502,
    503,
    504,
    505,
    506,
    ApiMethodId::ApiBotsSendcustomrequest as i32 as u32,
    ApiMethodId::ApiBotsGetbotcommands as i32 as u32,
    ApiMethodId::ApiE2eeUploadidentitykey as i32 as u32,
    ApiMethodId::ApiE2eeCheckidentitykey as i32 as u32,
    ApiMethodId::ApiE2eeUploadsignedprekey as i32 as u32,
    ApiMethodId::ApiE2eeUploadonetimeprekeys as i32 as u32,
    ApiMethodId::ApiE2eeGetkeybundle as i32 as u32,
    ApiMethodId::ApiE2eeGetprekeycount as i32 as u32,
    ApiMethodId::ApiE2eeGetdevices as i32 as u32,
    ApiMethodId::ApiMessagesDiscardencryption as i32 as u32,
    ApiMethodId::ApiMessagesSetencryptedtyping as i32 as u32,
    ApiMethodId::ApiMessagesReadencryptedhistory as i32 as u32,
    ApiMethodId::ApiMessagesSendencrypted as i32 as u32,
    ApiMethodId::ApiMessagesSendencryptedfile as i32 as u32,
    ApiMethodId::ApiMessagesSendencryptedservice as i32 as u32,
    ApiMethodId::ApiBotsAddpreviewmedia as i32 as u32,
    ApiMethodId::ApiBotsAllowsendmessage as i32 as u32,
    ApiMethodId::ApiBotsAnswerwebhookjsonquery as i32 as u32,
    ApiMethodId::ApiBotsCansendmessage as i32 as u32,
    ApiMethodId::ApiBotsCheckdownloadfileparams as i32 as u32,
    ApiMethodId::ApiBotsDeletepreviewmedia as i32 as u32,
    ApiMethodId::ApiBotsEditpreviewmedia as i32 as u32,
    ApiMethodId::ApiBotsGetadminedbots as i32 as u32,
    ApiMethodId::ApiBotsGetbotinfo as i32 as u32,
    ApiMethodId::ApiBotsGetbotmenubutton as i32 as u32,
    ApiMethodId::ApiBotsGetbotrecommendations as i32 as u32,
    ApiMethodId::ApiBotsGetpopularappbots as i32 as u32,
    ApiMethodId::ApiBotsGetpreviewinfo as i32 as u32,
    ApiMethodId::ApiBotsGetpreviewmedias as i32 as u32,
    ApiMethodId::ApiBotsInvokewebviewcustommethod as i32 as u32,
    ApiMethodId::ApiBotsReorderpreviewmedias as i32 as u32,
    ApiMethodId::ApiBotsReorderusernames as i32 as u32,
    ApiMethodId::ApiBotsResetbotcommands as i32 as u32,
    ApiMethodId::ApiBotsSetbotbroadcastdefaultadminrights as i32 as u32,
    ApiMethodId::ApiBotsSetbotcommands as i32 as u32,
    ApiMethodId::ApiBotsSetbotgroupdefaultadminrights as i32 as u32,
    ApiMethodId::ApiBotsSetbotinfo as i32 as u32,
    ApiMethodId::ApiBotsSetbotmenubutton as i32 as u32,
    ApiMethodId::ApiBotsSetcustomverification as i32 as u32,
    ApiMethodId::ApiBotsToggleuseremojistatuspermission as i32 as u32,
    ApiMethodId::ApiBotsToggleusername as i32 as u32,
    ApiMethodId::ApiBotsUpdatestarrefprogram as i32 as u32,
    ApiMethodId::ApiBotsUpdateuseremojistatus as i32 as u32,
    ApiMethodId::ApiStickersAddstickertoset as i32 as u32,
    ApiMethodId::ApiStickersChangesticker as i32 as u32,
    ApiMethodId::ApiStickersChangestickerposition as i32 as u32,
    ApiMethodId::ApiStickersCheckshortname as i32 as u32,
    ApiMethodId::ApiStickersCreatestickerset as i32 as u32,
    ApiMethodId::ApiStickersDeletestickerset as i32 as u32,
    ApiMethodId::ApiStickersRemovestickerfromset as i32 as u32,
    ApiMethodId::ApiStickersRenamestickerset as i32 as u32,
    ApiMethodId::ApiStickersReplacesticker as i32 as u32,
    ApiMethodId::ApiStickersSetstickersetthumb as i32 as u32,
    ApiMethodId::ApiStickersSuggestshortname as i32 as u32,
    ApiMethodId::ApiMessagesGetallstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetfavedstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetfeaturedstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetrecentstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetsavedgifs as i32 as u32,
    ApiMethodId::ApiMessagesSearchstickersets as i32 as u32,
    ApiMethodId::ApiMessagesGetoldfeaturedstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetarchivedstickers as i32 as u32,
    ApiMethodId::ApiMessagesReadfeaturedstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetmaskstickers as i32 as u32,
    ApiMethodId::ApiMessagesGetemojistickers as i32 as u32,
    ApiMethodId::ApiMessagesGetfeaturedemojistickers as i32 as u32,
    ApiMethodId::ApiMessagesGetstickerset as i32 as u32,
    ApiMethodId::ApiMessagesSaverecentsticker as i32 as u32,
    ApiMethodId::ApiMessagesGetattachedstickers as i32 as u32,
    ApiMethodId::ApiMessagesClearrecentstickers as i32 as u32,
    ApiMethodId::ApiContactsAcceptcontact as i32 as u32,
    ApiMethodId::ApiContactsAddcontact as i32 as u32,
    ApiMethodId::ApiContactsBlockfromreplies as i32 as u32,
    ApiMethodId::ApiContactsDeletebyphones as i32 as u32,
    ApiMethodId::ApiContactsEditclosefriends as i32 as u32,
    ApiMethodId::ApiContactsExportcontacttoken as i32 as u32,
    ApiMethodId::ApiContactsGetbirthdays as i32 as u32,
    ApiMethodId::ApiContactsGetcontactids as i32 as u32,
    ApiMethodId::ApiContactsGetlocated as i32 as u32,
    ApiMethodId::ApiContactsGetsaved as i32 as u32,
    ApiMethodId::ApiContactsGetsponsoredpeers as i32 as u32,
    ApiMethodId::ApiContactsGettoppeers as i32 as u32,
    ApiMethodId::ApiContactsImportcontacttoken as i32 as u32,
    ApiMethodId::ApiContactsResetsaved as i32 as u32,
    ApiMethodId::ApiContactsResettoppeerrating as i32 as u32,
    ApiMethodId::ApiContactsResolvephone as i32 as u32,
    ApiMethodId::ApiContactsResolveusername as i32 as u32,
    ApiMethodId::ApiContactsSetblocked as i32 as u32,
    ApiMethodId::ApiContactsToggletoppeers as i32 as u32,
    ApiMethodId::ApiContactsUpdatecontactnote as i32 as u32,
    ApiMethodId::ApiUsersGetrequirementstocontact as i32 as u32,
    ApiMethodId::ApiUsersGetsavedmusic as i32 as u32,
    ApiMethodId::ApiUsersGetsavedmusicbyid as i32 as u32,
    ApiMethodId::ApiUsersGetusers as i32 as u32,
    ApiMethodId::ApiUsersSetsecurevalueerrors as i32 as u32,
    ApiMethodId::ApiUsersSuggestbirthday as i32 as u32,
    ApiMethodId::ApiFeedBindMessage as i32 as u32,
    ApiMethodId::ApiFeedGetMessageRef as i32 as u32,
    ApiMethodId::ApiFeedGetInteraction as i32 as u32,
    ApiMethodId::ApiFeedSetFavorite as i32 as u32,
    ApiMethodId::ApiChannelsGetchannels as i32 as u32,
    ApiMethodId::ApiChannelsGetparticipants as i32 as u32,
    ApiMethodId::ApiChannelsGetmessages as i32 as u32,
    ApiMethodId::ApiChannelsGetparticipant as i32 as u32,
    ApiMethodId::ApiChannelsGetfullchannel as i32 as u32,
    ApiMethodId::ApiChannelsCreatechannel as i32 as u32,
    ApiMethodId::ApiChannelsJoinchannel as i32 as u32,
    ApiMethodId::ApiChannelsLeavechannel as i32 as u32,
    ApiMethodId::ApiChannelsEditadmin as i32 as u32,
    ApiMethodId::ApiChannelsEditbanned as i32 as u32,
    ApiMethodId::ApiChannelsEditcreator as i32 as u32,
    ApiMethodId::ApiChannelsEdittitle as i32 as u32,
    ApiMethodId::ApiChannelsEditphoto as i32 as u32,
    ApiMethodId::ApiChannelsEditlocation as i32 as u32,
    ApiMethodId::ApiChannelsCheckusername as i32 as u32,
    ApiMethodId::ApiChannelsUpdateusername as i32 as u32,
    ApiMethodId::ApiChannelsToggleusername as i32 as u32,
    ApiMethodId::ApiChannelsDeactivateallusernames as i32 as u32,
    ApiMethodId::ApiChannelsReorderusernames as i32 as u32,
    ApiMethodId::ApiChannelsConverttogigagroup as i32 as u32,
    ApiMethodId::ApiChannelsDeletechannel as i32 as u32,
    ApiMethodId::ApiChannelsToggleslowmode as i32 as u32,
    ApiMethodId::ApiChannelsToggleforum as i32 as u32,
    ApiMethodId::ApiChannelsTogglesignatures as i32 as u32,
    ApiMethodId::ApiChannelsToggleprehistoryhidden as i32 as u32,
    ApiMethodId::ApiChannelsToggleantispam as i32 as u32,
    ApiMethodId::ApiChannelsSetstickers as i32 as u32,
    ApiMethodId::ApiChannelsSetemojistickers as i32 as u32,
    ApiMethodId::ApiChannelsRestrictsponsoredmessages as i32 as u32,
    ApiMethodId::ApiChannelsSetbooststounblockrestrictions as i32 as u32,
    ApiMethodId::ApiChannelsDeletehistory as i32 as u32,
    ApiMethodId::ApiChannelsDeleteparticipanthistory as i32 as u32,
    ApiMethodId::ApiChannelsGetadminlog as i32 as u32,
    ApiMethodId::ApiChannelsExportmessagelink as i32 as u32,
    ApiMethodId::ApiChannelsGetadminedpublicchannels as i32 as u32,
    ApiMethodId::ApiChannelsGetleftchannels as i32 as u32,
    ApiMethodId::ApiChannelsGetgroupsfordiscussion as i32 as u32,
    ApiMethodId::ApiChannelsSetdiscussiongroup as i32 as u32,
    ApiMethodId::ApiChannelsGetchannelrecommendations as i32 as u32,
    ApiMethodId::ApiChannelsGetinactivechannels as i32 as u32,
    ApiMethodId::ApiChannelsGetsendas as i32 as u32,
    ApiMethodId::ApiChannelsGetmessageauthor as i32 as u32,
    ApiMethodId::ApiChannelsReportspam as i32 as u32,
    ApiMethodId::ApiChannelsReportantispamfalsepositive as i32 as u32,
    ApiMethodId::ApiChannelsTogglejoinrequest as i32 as u32,
    ApiMethodId::ApiChannelsTogglejointosend as i32 as u32,
    ApiMethodId::ApiChannelsToggleparticipantshidden as i32 as u32,
    ApiMethodId::ApiChannelsToggleviewforumasmessages as i32 as u32,
    ApiMethodId::ApiChannelsUpdatecolor as i32 as u32,
    ApiMethodId::ApiChannelsUpdateemojistatus as i32 as u32,
    ApiMethodId::ApiChannelsUpdatepaidmessagesprice as i32 as u32,
    ApiMethodId::ApiChannelsChecksearchpostsflood as i32 as u32,
    ApiMethodId::ApiChannelsSetmainprofiletab as i32 as u32,
    ApiMethodId::ApiChannelsToggleautotranslation as i32 as u32,
    ApiMethodId::ApiMessagesHidechatjoinrequest as i32 as u32,
    ApiMethodId::ApiMessagesHideallchatjoinrequests as i32 as u32,
    ApiMethodId::ApiMessagesGetforumtopics as i32 as u32,
    ApiMethodId::ApiMessagesGetforumtopicsbyid as i32 as u32,
    ApiMethodId::ApiChannelsSearchposts as i32 as u32,
    ApiMethodId::ApiMessagesCreateforumtopic as i32 as u32,
    ApiMethodId::ApiMessagesEditforumtopic as i32 as u32,
    ApiMethodId::ApiMessagesUpdatepinnedforumtopic as i32 as u32,
    ApiMethodId::ApiMessagesDeletetopichistory as i32 as u32,
    ApiMethodId::ApiChannelsInvitetochannel as i32 as u32,
    ApiMethodId::ApiChannelsDeletemessages as i32 as u32,
    ApiMethodId::ApiChannelsReadhistory as i32 as u32,
    ApiMethodId::ApiChannelsReadmessagecontents as i32 as u32,
    ApiMethodId::ApiMessagesReorderpinnedforumtopics as i32 as u32,
];

/// Status for an auth store outage (retryable; never the internal cause).
pub fn auth_unavailable() -> Status {
    Status {
        code: error_code::UNAVAILABLE,
        safe_message: "AUTH_SESSION_SERVICE_UNAVAILABLE".to_string(),
        retryable: true,
        retry_after_ms: 1_000,
        ..Default::default()
    }
}

/// An exact Noise application reference and its authenticated host scope.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wire2EnvelopeHost {
    /// Exact application reference carried in the Noise prologue.
    pub app_ref: String,
    /// Protocol app ID issued for this host and environment.
    pub app_id: i64,
    /// Tenant owning the protocol app binding.
    pub tenant_id: Uuid,
}

/// Deployment setting containing the JSON array of Wire2 application bindings.
pub const WIRE2_ENVELOPE_HOSTS_ENV: &str = "MP_WIRE2_ENVELOPE_V2_HOSTS";

/// Validates the host policy in memory before the gateway starts opening its storage.
///
/// An empty list lets compatibility hosts keep the legacy protocol enabled. An embedding
/// that requires v2 hosts can require a nonempty list after parsing.
pub fn parse_wire2_envelope_hosts(raw: &str) -> io::Result<Vec<Wire2EnvelopeHost>> {
    let hosts: Vec<Wire2EnvelopeHost> = serde_json::from_str(raw).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{WIRE2_ENVELOPE_HOSTS_ENV} is invalid"),
        )
    })?;
    Wire2EnvelopePolicy::new(&hosts).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{WIRE2_ENVELOPE_HOSTS_ENV}: {error}"),
        )
    })?;
    Ok(hosts)
}

/// Immutable allowlist shared by Noise capability selection and credential verification.
pub struct Wire2EnvelopePolicy(BTreeMap<String, (i64, Uuid)>);

impl Wire2EnvelopePolicy {
    /// Validates each reference and scope before installing the startup policy.
    fn new(hosts: &[Wire2EnvelopeHost]) -> ProtocolResult<Self> {
        let mut bindings = BTreeMap::new();
        for host in hosts {
            if host.app_ref.is_empty()
                || host.app_ref.trim() != host.app_ref
                || host.app_ref.len() > usize::from(u16::MAX)
                || host.app_ref.chars().any(char::is_control)
                || host.app_id <= 0
                || host.tenant_id.is_nil()
            {
                return Err(ProtocolError::InternalError(
                    "invalid Wire2 envelope host binding".into(),
                ));
            }
            if bindings
                .insert(host.app_ref.clone(), (host.app_id, host.tenant_id))
                .is_some()
            {
                return Err(ProtocolError::InternalError(
                    "duplicate Wire2 envelope application reference".into(),
                ));
            }
        }
        Ok(Self(bindings))
    }

    /// Proves that an offered application names the same tenant and host as the credential.
    pub fn matches_identity(&self, app_ref: &str, identity: &AuthenticatedIdentity) -> bool {
        let Some((app_id, tenant_id)) = self.0.get(app_ref) else {
            return false;
        };
        identity.app_id == *app_id && Uuid::parse_str(&identity.tenant_id).ok() == Some(*tenant_id)
    }
}

impl AcceptPolicy for Wire2EnvelopePolicy {
    /// Selects offered envelope capabilities for allowlisted application references.
    fn accept(&self, prologue: &Prologue, offer: &ClientOffer) -> WireResult<ServerAccept> {
        let mut accept = DefaultAcceptPolicy::default().accept(prologue, offer)?;
        if self.0.contains_key(&prologue.app_ref)
            && offer
                .capabilities
                .iter()
                .any(|name| name == MESSAGE_ENVELOPE_V2)
        {
            accept.capabilities.push(MESSAGE_ENVELOPE_V2.to_owned());
            if offer
                .capabilities
                .iter()
                .any(|name| name == BASIC_GROUP_DIALOGS_V1)
            {
                accept.capabilities.push(BASIC_GROUP_DIALOGS_V1.to_owned());
            }
        }
        Ok(accept)
    }
}

/// Owns one Wire2 session orchestrator for a gateway.
#[derive(Default)]
pub struct Wire2Gateway {
    auth: OnceLock<Arc<Wire2SessionAuth>>,
    envelope_policy: Option<Arc<Wire2EnvelopePolicy>>,
    shared_resume: Option<Arc<dyn SharedResumeStore>>,
}

impl Wire2Gateway {
    /// Shares the host allowlist between the Noise handshake and credential checks.
    pub fn install_envelope_policy(
        &mut self,
        hosts: &[Wire2EnvelopeHost],
        keys: &ServerKeyManager,
    ) -> ProtocolResult<()> {
        if !hosts.is_empty() {
            let policy = Arc::new(Wire2EnvelopePolicy::new(hosts)?);
            keys.set_accept_policy(policy.clone());
            self.envelope_policy = Some(policy);
        }
        Ok(())
    }

    /// Installs detached-session storage before initializing the gateway.
    pub fn set_shared_resume(&mut self, store: Arc<dyn SharedResumeStore>) {
        self.shared_resume = Some(store);
    }

    /// Lazily selects the host's authority and shares one orchestrator per gateway.
    pub fn session_auth(
        &self,
        authority: impl FnOnce(Option<Arc<Wire2EnvelopePolicy>>) -> Arc<dyn SessionAuthenticator>,
    ) -> Arc<Wire2SessionAuth> {
        Arc::clone(self.auth.get_or_init(|| {
            let mut auth = Wire2SessionAuth::new(authority(self.envelope_policy.clone()));
            if let Some(store) = &self.shared_resume {
                auth = auth.with_shared_resume(store.clone());
            }
            Arc::new(auth)
        }))
    }
}

impl std::fmt::Debug for Wire2Gateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire2Gateway")
            .field("initialized", &self.auth.get().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::server::session_auth::{AuthFuture, AuthenticatedIdentity};

    /// Both roles parse the same valid bindings, including the compatibility empty list.
    #[test]
    fn should_parse_valid_wire2_host_bindings() {
        assert!(parse_wire2_envelope_hosts("[]").unwrap().is_empty());
        let raw = r#"[{"app_ref":"fixture_sandbox","app_id":9,
            "tenant_id":"00000000-0000-0000-0000-000000000001"}]"#;
        let hosts = parse_wire2_envelope_hosts(raw).unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].app_ref, "fixture_sandbox");
        assert_eq!(hosts[0].app_id, 9);
        assert_eq!(hosts[0].tenant_id, Uuid::from_u128(1));
    }

    /// The group snapshot option requires both offers and the same allowlist as envelope sync.
    #[test]
    fn should_negotiate_basic_group_dialogs_only_with_an_allowed_envelope_offer() {
        use im_protocol::wire2::prologue::TransportKind;

        let policy = Wire2EnvelopePolicy::new(&[Wire2EnvelopeHost {
            app_ref: "fixture_sandbox".into(),
            app_id: 9,
            tenant_id: Uuid::from_u128(1),
        }])
        .unwrap();
        for (app, offered, expected) in [
            (
                "fixture_sandbox",
                &[MESSAGE_ENVELOPE_V2, BASIC_GROUP_DIALOGS_V1][..],
                &[MESSAGE_ENVELOPE_V2, BASIC_GROUP_DIALOGS_V1][..],
            ),
            (
                "fixture_sandbox",
                &[MESSAGE_ENVELOPE_V2][..],
                &[MESSAGE_ENVELOPE_V2][..],
            ),
            ("fixture_sandbox", &[BASIC_GROUP_DIALOGS_V1][..], &[][..]),
            (
                "another_sandbox",
                &[MESSAGE_ENVELOPE_V2, BASIC_GROUP_DIALOGS_V1][..],
                &[][..],
            ),
        ] {
            let prologue = Prologue {
                app_ref: app.into(),
                server_key_id: [0; 8],
                client_build: "fixture".into(),
                transport: TransportKind::Wss,
            };
            let offer = ClientOffer {
                capabilities: offered.iter().map(|name| (*name).to_owned()).collect(),
                ..Default::default()
            };
            assert_eq!(
                policy.accept(&prologue, &offer).unwrap().capabilities,
                expected
            );
        }
    }

    #[rstest::rstest]
    #[case::bad_json(r#"{"fixture_private_value":}"#)]
    #[case::unknown_field(r#"[{"app_ref":"demo","app_id":9,"tenant_id":"00000000-0000-0000-0000-000000000001","fixture_private_value":true}]"#)]
    #[case::zero_app(r#"[{"app_ref":"fixture_private_value","app_id":0,"tenant_id":"00000000-0000-0000-0000-000000000001"}]"#)]
    #[case::nil_tenant(r#"[{"app_ref":"fixture_private_value","app_id":9,"tenant_id":"00000000-0000-0000-0000-000000000000"}]"#)]
    #[case::untrimmed_reference(r#"[{"app_ref":" fixture_private_value","app_id":9,"tenant_id":"00000000-0000-0000-0000-000000000001"}]"#)]
    fn should_reject_invalid_wire2_hosts_without_rendering_the_input(#[case] raw: &str) {
        let error = parse_wire2_envelope_hosts(raw).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains(WIRE2_ENVELOPE_HOSTS_ENV));
        assert!(!error.to_string().contains("fixture_private_value"));
    }

    struct RejectsUnknownCredentials;

    impl SessionAuthenticator for RejectsUnknownCredentials {
        /// Supplies a fail-closed authority for the gateway lifecycle contract.
        fn verify_access_token<'a>(
            &'a self,
            _access_token: &'a str,
        ) -> AuthFuture<'a, AuthenticatedIdentity> {
            Box::pin(async { Err(im_protocol::wire2::auth::credentials_rejected()) })
        }
    }

    /// Each gateway constructs its authority once and owns a separate local resume cache.
    #[test]
    fn should_bind_one_authority_and_local_resume_cache_per_gateway() {
        let first = Wire2Gateway::default();
        let second = Wire2Gateway::default();
        let active = first.session_auth(|_| Arc::new(RejectsUnknownCredentials));
        let again = first.session_auth(|_| panic!("authority was already initialized"));
        let peer = second.session_auth(|_| Arc::new(RejectsUnknownCredentials));
        assert!(Arc::ptr_eq(&active, &again));
        assert!(!Arc::ptr_eq(active.resume_store(), peer.resume_store()));
    }
}
