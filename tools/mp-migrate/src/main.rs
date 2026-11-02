//! mp-migrate — operational tool (f2 tasks 6.2–6.14, ops/cicd-and-migrations.md §6.1).
//!
//! mp-migrate bootstrap-local --admin-url <superuser url on database postgres>   (loopback only; idempotent)
//! mp-migrate up          --url <login url on mp_platform> [--set core|core,im]
//!                                                     gate → migrations as mp_migrator → roles.sql → rls.sql
//! mp-migrate status      --url <…>                    gate result, applied/pending, roles, owners, RLS tables
//! mp-migrate check       --url <service url>          exit 0 only when ready; 3 when migrations are pending
//! mp-migrate reset-local --admin-url <…>              drops only mp_platform (loopback only)
//! mp-migrate grant-local-service --admin-url <…>      after up: the local service login joins every runtime role
//!                                                     (mp_<d>_app, mp_<d>_worker, mp_ops_readonly; loopback only)
//! URLs may come from MP_MIGRATE_ADMIN_URL / MP_MIGRATE_URL; the local login password from MP_MIGRATE_PASSWORD.
//! `--set core,im` needs a build with `--features im`; the default set is `core`. URLs and passwords are never printed.

use mp_migrations::runner::MigrationSet;

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    BootstrapLocal { admin_url: String, password: String },
    Up { url: String, set: MigrationSet },
    Status { url: String },
    Check { url: String },
    ResetLocal { admin_url: String },
    GrantLocalService { admin_url: String },
}

const USAGE: &str = "usage: mp-migrate <bootstrap-local|up|status|check|reset-local|grant-local-service> [--url URL] [--admin-url URL] [--set core|core,im]";

/// Parses `args` (without the program name) with `env` as fallback for URLs and the password.
fn parse(args: &[String], env: &dyn Fn(&str) -> Option<String>) -> Result<Command, String> {
    let (cmd, rest) = args.split_first().ok_or_else(|| USAGE.to_string())?;
    let (mut url, mut admin_url, mut set) = (None, None, None);
    let mut i = 0;
    while i < rest.len() {
        let flag = rest[i].as_str();
        let value = rest.get(i + 1).cloned();
        match flag {
            "--url" | "--admin-url" | "--set" => {}
            _ => return Err(format!("unknown flag {flag}; {USAGE}")),
        }
        let value = value.ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            "--url" => url = Some(value),
            "--admin-url" => admin_url = Some(value),
            _ => set = Some(MigrationSet::parse(&value)?),
        }
        i += 2;
    }
    if set.is_some() && cmd != "up" {
        return Err(format!("--set applies to up only; {USAGE}"));
    }
    let need = |v: Option<String>, flag: &str, var: &str| {
        v.or_else(|| env(var))
            .ok_or_else(|| format!("missing {flag} (or {var})"))
    };
    match cmd.as_str() {
        "bootstrap-local" => Ok(Command::BootstrapLocal {
            admin_url: need(admin_url, "--admin-url", "MP_MIGRATE_ADMIN_URL")?,
            password: env("MP_MIGRATE_PASSWORD").unwrap_or_else(|| "local_dev_only".into()),
        }),
        "up" => Ok(Command::Up {
            url: need(url, "--url", "MP_MIGRATE_URL")?,
            set: set.unwrap_or(MigrationSet::Core),
        }),
        "status" => Ok(Command::Status {
            url: need(url, "--url", "MP_MIGRATE_URL")?,
        }),
        "check" => Ok(Command::Check {
            url: need(url, "--url", "MP_MIGRATE_URL")?,
        }),
        "reset-local" => Ok(Command::ResetLocal {
            admin_url: need(admin_url, "--admin-url", "MP_MIGRATE_ADMIN_URL")?,
        }),
        "grant-local-service" => Ok(Command::GrantLocalService {
            admin_url: need(admin_url, "--admin-url", "MP_MIGRATE_ADMIN_URL")?,
        }),
        other => Err(format!("unknown command {other}; {USAGE}")),
    }
}

/// Runs one command; returns the process exit code (3 = migrations pending).
fn run(cmd: Command) -> i32 {
    use mp_migrations::runner;
    let printed = |s: &runner::Status| {
        println!(
            "gate ok; applied {}; pending {}; mp_ roles {}; RLS tables {}; schemas not owned by mp_migrator: {}",
            s.applied,
            s.pending.len(),
            s.roles,
            s.rls_tables,
            if s.foreign_owned_schemas.is_empty() { "none".to_string() } else { s.foreign_owned_schemas.join(",") }
        );
    };
    let result = match cmd {
        Command::BootstrapLocal {
            admin_url,
            password,
        } => {
            runner::bootstrap_local(&admin_url, &password).map(|()| println!("bootstrap-local ok"))
        }
        Command::Up { url, set } => runner::up(&url, set).map(|r| {
            println!(
                "up ok ({set:?}): {} migrations applied; roles.sql and rls.sql applied",
                r.applied.len()
            )
        }),
        Command::Status { url } => mp_migrations::lock::verify(
            mp_migrations::embedded::EMBEDDED_FILES,
            mp_migrations::embedded::LOCK_JSON,
        )
        .map_err(runner::RunError::Lock)
        .and_then(|_| runner::status(&url))
        .map(|s| printed(&s)),
        Command::Check { url } => runner::check(&url).map(|s| {
            printed(&s);
            println!("check ok: ready");
        }),
        Command::ResetLocal { admin_url } => runner::reset_local(&admin_url)
            .map(|()| println!("reset-local ok: mp_platform dropped")),
        Command::GrantLocalService { admin_url } => runner::grant_local_service(&admin_url)
            .map(|n| println!("grant-local-service ok: mp_service_local is a member of {n} roles")),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("mp-migrate: {e}");
            e.exit_code()
        }
    }
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse(&args, &|k| std::env::var(k).ok()) {
        Ok(cmd) => run(cmd),
        Err(e) => {
            eprintln!("mp-migrate: {e}");
            2
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn should_parse_each_subcommand_with_explicit_flags() {
        assert_eq!(
            parse(&args("up --url postgres://a"), &no_env),
            Ok(Command::Up {
                url: "postgres://a".into(),
                set: MigrationSet::Core
            })
        );
        assert_eq!(
            parse(&args("up --set core,im --url u"), &no_env),
            Ok(Command::Up {
                url: "u".into(),
                set: MigrationSet::CoreIm
            })
        );
        assert_eq!(
            parse(&args("status --url u"), &no_env),
            Ok(Command::Status { url: "u".into() })
        );
        assert_eq!(
            parse(&args("check --url u"), &no_env),
            Ok(Command::Check { url: "u".into() })
        );
        assert_eq!(
            parse(&args("reset-local --admin-url a"), &no_env),
            Ok(Command::ResetLocal {
                admin_url: "a".into()
            })
        );
        assert_eq!(
            parse(&args("grant-local-service --admin-url a"), &no_env),
            Ok(Command::GrantLocalService {
                admin_url: "a".into()
            })
        );
        assert_eq!(
            parse(&args("bootstrap-local --admin-url a"), &no_env),
            Ok(Command::BootstrapLocal {
                admin_url: "a".into(),
                password: "local_dev_only".into()
            })
        );
    }

    #[test]
    fn should_fall_back_to_environment_variables() {
        let env = |k: &str| match k {
            "MP_MIGRATE_URL" => Some("env-url".to_string()),
            "MP_MIGRATE_ADMIN_URL" => Some("env-admin".to_string()),
            "MP_MIGRATE_PASSWORD" => Some("env-pw".to_string()),
            _ => None,
        };
        assert_eq!(
            parse(&args("up"), &env),
            Ok(Command::Up {
                url: "env-url".into(),
                set: MigrationSet::Core
            })
        );
        assert_eq!(
            parse(&args("bootstrap-local"), &env),
            Ok(Command::BootstrapLocal {
                admin_url: "env-admin".into(),
                password: "env-pw".into()
            })
        );
    }

    #[test]
    fn should_reject_missing_urls_unknown_commands_flags_and_sets() {
        assert!(parse(&args("up"), &no_env).unwrap_err().contains("--url"));
        assert!(parse(&args("reset-local"), &no_env)
            .unwrap_err()
            .contains("--admin-url"));
        assert!(parse(&args("migrate --url u"), &no_env)
            .unwrap_err()
            .contains("unknown command"));
        assert!(parse(&args("up --url u --force"), &no_env)
            .unwrap_err()
            .contains("unknown flag"));
        assert!(parse(&args("up --url u --set im"), &no_env)
            .unwrap_err()
            .contains("unknown migration set"));
        assert!(parse(&args("check --url u --set core"), &no_env)
            .unwrap_err()
            .contains("up only"));
        assert!(parse(&args(""), &no_env).unwrap_err().contains("usage"));
    }
}
