"""Run the interval migration against a disposable local PostgreSQL cluster and the exact 0141 base."""

import argparse
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(__file__).resolve().parent / "fixtures"
MIGRATION = ROOT / "db/migrations/im/2026-12-03-000142_0142_im_group_member_period_ordinal"


def run(command, env=None, stdin=None, timeout=30):
    """Runs one bounded fixture process while keeping URL secrets in the environment."""
    subprocess.run(command, env=env, input=stdin, text=True, check=True, timeout=timeout)


def require_fixture_space():
    """Keeps a substantial host reserve for this small SQL-only test cluster."""
    if shutil.disk_usage(ROOT).free < 12 * 1024**3:
        raise RuntimeError("temporary SQL fixture requires 12 GiB of host disk reserve")


def available_port():
    """Obtains a loopback port for the isolated fixture process."""
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def assert_safe_rollback(psql):
    """The old uniqueness key cannot represent both same-position intervals."""
    down = (MIGRATION / "down.sql").read_text()
    result = subprocess.run(
        [*psql, "-1", "-v", "VERBOSITY=verbose"],
        input="SET ROLE mp_migrator;\n" + down,
        text=True, capture_output=True, timeout=30,
    )
    if result.returncode != 3 or "23505" not in result.stderr or "group_member_period_pkey" not in result.stderr:
        raise RuntimeError(f"rollback must fail atomically on distinct intervals: {result.stderr}")
    run([*psql, "-f", FIXTURES / "group-member-periods-boundaries.sql"])
    print("same-position history and open membership constraint survive rejected rollback", flush=True)


def exercise(migrate, pg, baseline):
    """Applies the shipped base with the real migrator, then tests 0142 as actual SQL."""
    require_fixture_space()
    with tempfile.TemporaryDirectory(prefix="miniapp-member-period-") as scratch:
        home = Path(scratch)
        data = home / "data"
        password = secrets.token_hex(18)
        secret = home / "init-password"
        secret.touch(mode=0o600)
        secret.write_text(password + "\n")
        admin = "fixture_admin"
        run([pg / "initdb", "-D", data, "-U", admin, "--no-locale", "-E", "UTF8",
             "--auth-local=trust", "--auth-host=scram-sha-256", "--pwfile", secret])
        secret.unlink()
        port = available_port()
        opts = (
            f"-h 127.0.0.1 -p {port} -k {home} -c shared_buffers=16MB "
            "-c max_connections=12 -c log_min_messages=warning"
        )
        started = False
        try:
            run([pg / "pg_ctl", "-D", data, "-l", home / "postgres.log", "-o", opts,
                 "-w", "-t", "10", "start"])
            started = True
            origin = f"postgres://{admin}:{password}@127.0.0.1:{port}"
            run([migrate, "bootstrap-local"], env={**os.environ, "MP_MIGRATE_ADMIN_URL": origin + "/postgres"})
            run([migrate, "up", "--set", "core,im"], env={**os.environ, "MP_MIGRATE_URL": origin + "/mp_platform"})
            psql = [pg / "psql", "-X", "-v", "ON_ERROR_STOP=1", "-h", home, "-p",
                    str(port), "-U", admin, "-d", "mp_platform"]
            run([*psql, "-f", FIXTURES / "group-member-periods.sql"])
            if not baseline:
                up = (MIGRATION / "up.sql").read_text()
                down = (MIGRATION / "down.sql").read_text()
                # Exercise clean rollback and reapplication before rows diverge from the old key.
                run([*psql, "-1"], stdin=f"SET ROLE mp_migrator;\n{up}\n{down}\n{up}\n")
                run([*psql], stdin="SET ROLE mp_migrator;\n" + (ROOT / "db/roles.sql").read_text())
                run([*psql], stdin="SET ROLE mp_migrator;\n" + (ROOT / "db/rls.sql").read_text())
            run([*psql, "-f", FIXTURES / "group-member-periods-rejoin.sql"])
            assert_safe_rollback(psql)
        finally:
            if started or (data / "postmaster.pid").is_file():
                run([pg / "pg_ctl", "-D", data, "-m", "immediate", "-w", "-t", "10", "stop"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-migrate", type=Path, required=True)
    parser.add_argument("--postgres-bin", type=Path, required=True)
    parser.add_argument("--baseline", action="store_true", help="Run the contract without 0142 (expected failure)")
    opts = parser.parse_args()
    exercise(opts.base_migrate.resolve(strict=True), opts.postgres_bin.resolve(strict=True), opts.baseline)
