//! `MP_ROLE` parsing and the role → HTTP surface / worker mapping (services/mp-server.md §4, §8.1).
//!
//! A process runs one or more roles (`all | api | worker | im | auth`, comma separated, e.g. `api,auth`).
//! Roles only isolate load; they never change code boundaries. An unknown or empty role fails startup.

use std::collections::BTreeSet;
use std::fmt;

/// One `MP_ROLE` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    All,
    Api,
    Worker,
    Im,
    Auth,
}

impl Role {
    pub const ALL_VALUES: [Role; 5] = [Role::All, Role::Api, Role::Worker, Role::Im, Role::Auth];

    pub fn as_str(self) -> &'static str {
        match self {
            Role::All => "all",
            Role::Api => "api",
            Role::Worker => "worker",
            Role::Im => "im",
            Role::Auth => "auth",
        }
    }

    fn parse_one(raw: &str) -> Option<Role> {
        Role::ALL_VALUES
            .into_iter()
            .find(|role| role.as_str() == raw)
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// HTTP surfaces of mp-server.md §5 (the scopes themselves are built by f2 group 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Surface {
    /// dev / tenant / admin consoles.
    Console,
    Public,
    Dist,
    /// `/oauth2`.
    OAuth,
    /// `/.well-known`.
    WellKnown,
    /// `/v1/open`.
    Open,
    /// `/api/v1/health/*`, `/metrics`, `/api/v1/version`.
    Health,
}

/// Background workers of mp-server.md §8.1 (lease name = worker name).
pub const BACKGROUND_WORKERS: &[&str] = &[
    "package_validator",
    "review_sla",
    "search_indexer",
    "outbox_relay_search",
    "search_rebuild",
    "analytics_flusher",
    "outbox_relay_analytics",
    "daily_snapshot",
    "webhook_deliverer",
    "outbox_relay_webhook",
    "mail_sender",
    "outbox_relay_mail",
    "oauth_revocation",
    "signing_key_rotation",
    "host_key_expirer",
    "quota_monthly_reset",
    "tenant_retention",
    "upload_session_reaper",
    "async_job_runner",
    "audit_mirror",
    "partition_maintainer",
    "ttl_cleaner",
    "dist_credential_cleanup",
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    "p2p_mailbox_cleanup",
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    "p2p_call_state_cleanup",
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    "p2p_peer_revocation",
];

/// Worker that the `auth` role may also run (§8.1 heading).
pub const AUTH_ROLE_WORKER: &str = "signing_key_rotation";

/// IM push worker (feature `im`, `im` role).
pub const IM_PUSH_WORKER: &str = "im_push";

/// `MP_ROLE` parse failure; startup must stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleError {
    Empty,
    Unknown(String),
}

impl fmt::Display for RoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoleError::Empty => write!(f, "MP_ROLE is empty; expected all|api|worker|im|auth"),
            RoleError::Unknown(role) => write!(
                f,
                "unknown MP_ROLE value '{role}'; expected all|api|worker|im|auth (comma separated)"
            ),
        }
    }
}

impl std::error::Error for RoleError {}

/// Parsed, de-duplicated set of roles of this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSet {
    roles: BTreeSet<Role>,
}

impl RoleSet {
    /// Parses a comma separated `MP_ROLE` value (surrounding whitespace ignored, case sensitive).
    pub fn parse(raw: &str) -> Result<Self, RoleError> {
        let mut roles = BTreeSet::new();
        for part in raw.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let role = Role::parse_one(part).ok_or_else(|| RoleError::Unknown(part.to_string()))?;
            roles.insert(role);
        }
        if roles.is_empty() {
            return Err(RoleError::Empty);
        }
        Ok(Self { roles })
    }

    pub fn roles(&self) -> impl Iterator<Item = Role> + '_ {
        self.roles.iter().copied()
    }

    /// True when the process runs `role` (directly or through `all`).
    pub fn includes(&self, role: Role) -> bool {
        self.roles.contains(&Role::All) || self.roles.contains(&role)
    }

    /// HTTP surfaces this process serves. Every role serves `Health`.
    pub fn surfaces(&self) -> BTreeSet<Surface> {
        let mut out = BTreeSet::from([Surface::Health]);
        if self.includes(Role::Api) {
            out.extend([Surface::Console, Surface::Public, Surface::Dist]);
        }
        if self.includes(Role::Auth) {
            out.extend([Surface::OAuth, Surface::WellKnown, Surface::Open]);
        }
        out
    }

    /// True when any business surface (anything but `Health`) is served.
    pub fn serves_business_http(&self) -> bool {
        self.surfaces().iter().any(|s| *s != Surface::Health)
    }

    /// Background workers this process may start (each still needs its PG lease, §8).
    pub fn workers(&self) -> BTreeSet<&'static str> {
        let mut out = BTreeSet::new();
        if self.includes(Role::Worker) {
            out.extend(BACKGROUND_WORKERS.iter().copied());
        }
        if self.includes(Role::Auth) {
            out.insert(AUTH_ROLE_WORKER);
        }
        if self.includes(Role::Im) {
            out.insert(IM_PUSH_WORKER);
        }
        out
    }

    /// True when the IM protocol server (port 8081) and IM routes belong to this process.
    pub fn runs_im(&self) -> bool {
        self.includes(Role::Im)
    }
}

impl fmt::Display for RoleSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.roles.iter().map(|r| r.as_str()).collect();
        f.write_str(&names.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_parse_api_and_auth_when_role_is_comma_list() {
        let set = RoleSet::parse(" api , auth,api").expect("valid roles");
        assert_eq!(set.roles().collect::<Vec<_>>(), vec![Role::Api, Role::Auth]);
        assert_eq!(set.to_string(), "api,auth");
        assert_eq!(
            set.surfaces(),
            BTreeSet::from([
                Surface::Console,
                Surface::Public,
                Surface::Dist,
                Surface::OAuth,
                Surface::WellKnown,
                Surface::Open,
                Surface::Health,
            ])
        );
        assert_eq!(set.workers(), BTreeSet::from([AUTH_ROLE_WORKER]));
        assert!(set.serves_business_http());
        assert!(!set.runs_im());
    }

    #[test]
    fn should_fail_startup_when_role_unknown() {
        assert_eq!(
            RoleSet::parse("api,billing"),
            Err(RoleError::Unknown("billing".into()))
        );
        assert_eq!(RoleSet::parse("API"), Err(RoleError::Unknown("API".into())));
        assert_eq!(RoleSet::parse(""), Err(RoleError::Empty));
        assert_eq!(RoleSet::parse(" , "), Err(RoleError::Empty));
        assert!(RoleError::Unknown("x".into())
            .to_string()
            .contains("MP_ROLE"));
    }

    #[test]
    fn should_serve_only_health_when_role_is_worker() {
        let set = RoleSet::parse("worker").expect("worker");
        assert_eq!(set.surfaces(), BTreeSet::from([Surface::Health]));
        assert!(!set.serves_business_http());
        let workers = set.workers();
        assert_eq!(workers.len(), BACKGROUND_WORKERS.len());
        assert!(workers.contains("partition_maintainer"));
        assert!(!workers.contains(IM_PUSH_WORKER));
    }

    #[test]
    fn should_serve_health_and_im_push_when_role_is_im() {
        let set = RoleSet::parse("im").expect("im");
        assert_eq!(set.surfaces(), BTreeSet::from([Surface::Health]));
        assert_eq!(set.workers(), BTreeSet::from([IM_PUSH_WORKER]));
        assert!(set.runs_im());
    }

    #[test]
    fn should_include_every_surface_and_worker_when_role_is_all() {
        let set = RoleSet::parse("all").expect("all");
        for role in Role::ALL_VALUES {
            assert!(set.includes(role), "{role}");
        }
        assert_eq!(set.surfaces().len(), 7);
        assert_eq!(set.workers().len(), BACKGROUND_WORKERS.len() + 1);
        assert!(set.runs_im());
    }
}
