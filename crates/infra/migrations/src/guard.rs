//! Guards for the local-only commands: a target must be a loopback host and the platform database.

/// A parsed local target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalTarget {
    pub host: String,
    pub port: u16,
    pub database: String,
}

/// Why a URL was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardError {
    /// Not a `postgres://` or `postgresql://` URL.
    BadUrl,
    /// Host is not 127.0.0.0/8, ::1 or localhost.
    NotLoopback(String),
    /// Database is not the allowed one.
    WrongDatabase(String),
}

/// Accepts `url` only when its host is loopback and its database equals `allowed_db`.
pub fn local_target(url: &str, allowed_db: &str) -> Result<LocalTarget, GuardError> {
    let u = parse(url)?;
    let host = u.host_str().unwrap_or_default().to_string();
    let loopback = match u.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        // postgres:// is a non-special scheme, so IPv4 literals arrive as opaque domains.
        Some(url::Host::Domain(d)) => {
            d.eq_ignore_ascii_case("localhost")
                || d.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        None => false,
    };
    if !loopback {
        return Err(GuardError::NotLoopback(host));
    }
    let database = u.path().trim_start_matches('/').to_string();
    if database != allowed_db {
        return Err(GuardError::WrongDatabase(database));
    }
    Ok(LocalTarget {
        host,
        port: u.port().unwrap_or(5432),
        database,
    })
}

/// Parses a postgres URL.
fn parse(url: &str) -> Result<url::Url, GuardError> {
    let u = url::Url::parse(url).map_err(|_| GuardError::BadUrl)?;
    if u.scheme() != "postgres" && u.scheme() != "postgresql" {
        return Err(GuardError::BadUrl);
    }
    Ok(u)
}

/// Same URL with its path replaced by `database` (admin URLs point at `postgres`; the bootstrap also needs the platform db).
pub fn with_database(url: &str, database: &str) -> Result<String, GuardError> {
    let mut u = parse(url)?;
    u.set_path(&format!("/{database}"));
    Ok(u.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case("postgres://u:p@127.0.0.1:25432/mp_platform", "127.0.0.1", 25432)]
    #[case(
        "postgresql://u@localhost/mp_platform?sslmode=disable",
        "localhost",
        5432
    )]
    #[case("postgres://u:p@[::1]:6000/mp_platform", "[::1]", 6000)]
    #[case("postgres://u:p@127.8.9.10:1/mp_platform", "127.8.9.10", 1)]
    fn should_accept_loopback_targets(#[case] url: &str, #[case] host: &str, #[case] port: u16) {
        assert_eq!(
            local_target(url, "mp_platform"),
            Ok(LocalTarget {
                host: host.into(),
                port,
                database: "mp_platform".into()
            })
        );
    }

    #[rstest]
    #[case("postgres://u:p@10.43.0.5:5432/mp_platform", GuardError::NotLoopback("10.43.0.5".into()))]
    #[case("postgres://u:p@db.prod.internal/mp_platform", GuardError::NotLoopback("db.prod.internal".into()))]
    #[case("postgres://u:p@127.0.0.1:25432/mp_other", GuardError::WrongDatabase("mp_other".into()))]
    #[case(
        "postgres://u:p@127.0.0.1:25432/",
        GuardError::WrongDatabase(String::new())
    )]
    #[case("mysql://u@127.0.0.1/mp_platform", GuardError::BadUrl)]
    #[case("not a url", GuardError::BadUrl)]
    fn should_refuse_shared_or_wrong_targets(#[case] url: &str, #[case] err: GuardError) {
        assert_eq!(local_target(url, "mp_platform"), Err(err));
    }

    #[test]
    fn should_swap_the_database_and_keep_credentials_and_query() {
        assert_eq!(
            with_database(
                "postgres://admin:pw@127.0.0.1:25432/postgres?sslmode=disable",
                "mp_platform"
            ),
            Ok("postgres://admin:pw@127.0.0.1:25432/mp_platform?sslmode=disable".to_string())
        );
        assert_eq!(with_database("x", "mp_platform"), Err(GuardError::BadUrl));
    }
}
