# mp-migrations — embedded migrations, hash gate, roles/RLS, readiness check and local bootstrap

Contract: [db/schema.md](../../../docs/detailed-design/db/schema.md), [rls-exempt.json](../../../docs/detailed-design/db/rls-exempt.json),
[ops/cicd-and-migrations.md §6](../../../docs/detailed-design/ops/cicd-and-migrations.md). CLI: [`tools/mp-migrate`](../../../tools/mp-migrate).

| API | What it does |
|---|---|
| `lock::verify(files, lock_json)` | `db/migrations.lock.json` gate over both sets. Each embedded file must carry its locked sha256 (`Changed`), must be locked (`Unlocked`), and each locked file must be embedded (`Missing`) |
| `embedded::{EMBEDDED_FILES, LOCK_JSON, ROLES_SQL, RLS_SQL, RLS_EXEMPT_JSON}` | `db/` and the RLS exemption contract, embedded at build time (build.rs) |
| `runner::CORE` / `runner::IM` | `embed_migrations!` of `db/migrations/core` (always) and `db/migrations/im` (feature `im`) |
| `runner::MigrationSet::{Core, CoreIm}` | `up --set core` (default) or `core,im` (needs the `im` feature); `compiled()` is what pending is counted against |
| `runner::bootstrap_local(admin_url, password)` | Superuser, loopback only, idempotent. Creates `mp_migrator` (NOLOGIN CREATEROLE), the `mp_migrate_local` login (member of `mp_migrator`), the `mp_service_local` login (never the owner) and the `mp_platform` database owned by `mp_migrator` (adopts an existing one) |
| `runner::up(url, set)` | Gate, then `SET ROLE mp_migrator`, pending migrations, `roles.sql`, `rls.sql`; returns the versions applied |
| `runner::status(url)` / `runner::check(url)` | `check` = gate + pending = 0 + schemas owned by `mp_migrator` + RLS coverage (`rls::coverage` against rls-exempt.json) + the connecting role is neither owner nor superuser. `RunError::exit_code()` is 3 when migrations are pending |
| `runner::assert_no_pending(url)` | Service startup assertion (mp-server.md §3 step 6): `Err` with exit code 3 when any compiled-in migration is pending |
| `runner::reset_local(admin_url)` | Drops only `mp_platform` (loopback only) |
| `guard::local_target`, `guard::with_database` | Refuse non-loopback hosts and other databases for the local-only commands |

Connections use diesel-async's `AsyncConnectionWrapper` (tokio-postgres), so no libpq is needed.

```sh
cargo test -p mp-migrations                                   # gate, guard, bootstrap SQL, RLS rules, CT-28 lock contract
scripts/migrate/test-env.sh run -- cargo test -p mp-migrations -- --ignored --test-threads=1   # live: journey, check fixtures, RLS, 0000–0014 contracts
node scripts/migrate/lock.mjs add                             # lock a new migration
node scripts/migrate/expand-only.mjs --base origin/master     # expand-only check of new migrations
scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh   # up → down → up
scripts/local/mp-db.sh up                                     # local journey: bootstrap → up → check
```
