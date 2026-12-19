//! CT-28 (f2 task 6.8): `db/migrations.lock.json` equals the embedded migration files of both sets, and its
//! `irreversible` list equals the migrations that have no down.sql.

use mp_migrations::{embedded, lock};

#[test]
fn migration_lock_contract_test() {
    let n = lock::verify(embedded::EMBEDDED_FILES, embedded::LOCK_JSON).expect(
        "db/migrations matches db/migrations.lock.json (run node scripts/migrate/lock.mjs add)",
    );
    assert_eq!(n, embedded::EMBEDDED_FILES.len());
    let ups: Vec<&str> = embedded::EMBEDDED_FILES
        .iter()
        .filter_map(|(f, _)| f.strip_suffix("/up.sql"))
        .collect();
    // The original f2 migrations are individually required even as the core set grows.
    for seq in 0..=14 {
        let prefix = format!("core/2026-10-30-{seq:06}_{seq:04}_");
        assert_eq!(
            ups.iter().filter(|name| name.starts_with(&prefix)).count(),
            1,
            "missing or duplicate original f2 migration {seq:04}"
        );
    }
    assert!(
        ups.iter().filter(|d| d.starts_with("im/")).count() >= 1,
        "im 0100+ (0100_ab_im_baseline, ADR-0007)"
    );
    let no_down: Vec<String> = ups
        .iter()
        .filter(|d| {
            !embedded::EMBEDDED_FILES
                .iter()
                .any(|(f, _)| *f == format!("{d}/down.sql"))
        })
        .map(|d| (*d).to_string())
        .collect();
    assert_eq!(
        lock::irreversible(embedded::LOCK_JSON).expect("lock"),
        no_down
    );
}

#[test]
fn native_otp_migrations_have_unique_versions_and_dependency_order() {
    let names: Vec<(String, String)> = mp_migrations::embedded::EMBEDDED_FILES
        .iter()
        .filter_map(|(path, _)| path.strip_suffix("/up.sql"))
        .filter(|path| path.starts_with("core/2026-12-03-00006") && path.contains("native_"))
        .map(|path| {
            let directory = path.rsplit('/').next().expect("migration directory");
            let version = directory.split('_').next().expect("migration version");
            (version.to_owned(), directory.to_owned())
        })
        .collect();
    let mut versions = std::collections::BTreeSet::new();
    for (version, directory) in &names {
        assert!(
            versions.insert(version),
            "duplicate Diesel migration version {version} in {directory}"
        );
    }
    let challenge = names
        .iter()
        .position(|(_, d)| d.contains("native_otp_challenge"))
        .expect("challenge migration");
    let retention = names
        .iter()
        .position(|(_, d)| d.contains("native_otp_retention"))
        .expect("retention migration");
    assert!(
        challenge < retention,
        "OTP challenge must run before retention index"
    );
}
