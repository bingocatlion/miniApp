#!/usr/bin/env python3
"""Check that cached migration embedding output compiles after the sources move."""

import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory


def main() -> None:
    """Compile the unchanged generated source with only the relocated inputs available."""
    repository = Path(__file__).resolve().parents[2]
    rustc = os.environ.get("RUSTC", "rustc")
    package = Path("crates/infra/migrations")

    with TemporaryDirectory(prefix="migration-embedding-relocation-") as folder:
        fixture = Path(folder)
        original = fixture / "original"
        relocated = fixture / "relocated"
        output = fixture / "target"
        (original / package).mkdir(parents=True)
        output.mkdir()

        files = {
            "db/migrations/core/fixture/up.sql": "core up\n",
            "db/migrations/core/fixture/down.sql": "core down\n",
            "db/migrations/core/fixture/metadata.toml": "run_in_transaction = false\n",
            "db/migrations/im/fixture/up.sql": "im up\n",
            "db/migrations/im/fixture/down.sql": "im down\n",
            "db/migrations.lock.json": "lock\n",
            "db/roles.sql": "roles\n",
            "db/rls.sql": "rls\n",
            "docs/detailed-design/db/rls-exempt.json": "exempt\n",
        }
        for relative, content in files.items():
            path = original / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")

        builder = fixture / "migration-build"
        subprocess.run(
            [rustc, "--edition=2021", repository / package / "build.rs", "-o", builder],
            check=True,
        )
        build_environment = os.environ | {
            "CARGO_MANIFEST_DIR": str(original / package),
            "OUT_DIR": str(output),
        }
        run = subprocess.run(
            [builder], cwd=original / package, env=build_environment,
            check=True, capture_output=True, text=True,
        )

        original.rename(relocated)
        probe = fixture / "probe.rs"
        probe.write_text(
            r'''include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

fn main() {
    assert_eq!(EMBEDDED_FILES, &[
        ("core/fixture/up.sql", &b"core up\n"[..]),
        ("core/fixture/down.sql", &b"core down\n"[..]),
        ("core/fixture/metadata.toml", &b"run_in_transaction = false\n"[..]),
        ("im/fixture/up.sql", &b"im up\n"[..]),
        ("im/fixture/down.sql", &b"im down\n"[..]),
    ]);
    assert_eq!(LOCK_JSON, "lock\n");
    assert_eq!(ROLES_SQL, "roles\n");
    assert_eq!(RLS_SQL, "rls\n");
    assert_eq!(RLS_EXEMPT_JSON, "exempt\n");
}
''',
            encoding="utf-8",
        )
        executable = fixture / "verify-embedding"
        compiled = subprocess.run(
            [rustc, "--edition=2021", probe, "-o", executable],
            cwd=relocated / package,
            env=build_environment | {"CARGO_MANIFEST_DIR": str(relocated / package)},
            capture_output=True, text=True,
        )
        assert compiled.returncode == 0, compiled.stderr
        subprocess.run([executable], check=True)
        for line in run.stdout.splitlines():
            if line.startswith("cargo:rerun-if-changed="):
                path = Path(line.split("=", 1)[1])
                assert not path.is_absolute(), path
                assert (relocated / package / path).exists(), path

    print("Cached migration embedding uses relocated sources and preserves all bytes")


if __name__ == "__main__":
    main()
