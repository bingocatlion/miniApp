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
    assert_eq!(
        ups.iter().filter(|d| d.starts_with("core/")).count(),
        15,
        "core 0000..0014"
    );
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
