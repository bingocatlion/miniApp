#!/usr/bin/env python3
"""Export reusable IM host sources from a committed workspace revision."""

import argparse
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
import tempfile


MEMBERS = (
    "crates/mp-server",
    "crates/mp-im",
    "crates/mp-im-protocol",
    "crates/mp-contract",
    "crates/mp-kernel",
    "crates/infra",
    "crates/infra/migrations",
    "crates/infra/observability",
    "tools/mp-migrate",
)

BUILD_INPUTS = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "db/migrations",
    "db/migrations.lock.json",
    "db/roles.sql",
    "db/rls.sql",
    "deploy/staging/im/Dockerfile",
    "deploy/staging/im/Dockerfile.dockerignore",
    "docs/contracts/catalog.json",
    "docs/contracts/log-fields.json",
    "docs/detailed-design/db/rls-exempt.json",
    "docs/server/README.md",
    "crates/infra/migrations/build.rs",
    "crates/mp-contract/build.rs",
    "crates/mp-im-protocol/build.rs",
    "crates/mp-im-protocol/proto",
    "crates/mp-server/build.rs",
    "crates/mp-server/casbin",
    "crates/mp-server/locales",
    "crates/mp-im/scylla/migrations",
    "crates/mp-server/scylla/migrations",
    "scripts/migrate/scylla-migrations.sh",
    "crates/mp-server/config/default.toml",
    "crates/mp-server/config/development.toml",
    "crates/mp-server/config/production.toml",
    "crates/mp-server/config/retired_im_menu_paths.txt",
    "crates/mp-server/config/rpc_method_manifest.json",
    "crates/mp-server/config/rpc_message_envelope_manifest.json",
    "crates/mp-server/config/prometheus/alerts.backend.rules.yml",
    "crates/mp-server/config/monitoring/alerts.updates.rules.yml",
)


def copy_committed_sources(repo, revision, staging):
    """Copy only committed build inputs and reject links in the source archive."""
    package_paths = [f"{member}/{part}" for member in MEMBERS for part in ("Cargo.toml", "src")]
    archive = staging / "sources.tar"
    subprocess.run(
        [
            "git", "archive", "--format=tar", f"--output={archive}", revision, "--",
            *BUILD_INPUTS, *package_paths,
        ],
        cwd=repo,
        check=True,
    )
    export = staging / "workspace"
    export.mkdir()
    with tarfile.open(archive) as source:
        for entry in source.getmembers():
            relative = PurePosixPath(entry.name)
            if relative.is_absolute() or ".." in relative.parts or not (entry.isfile() or entry.isdir()):
                raise ValueError(f"unsupported archive entry: {entry.name}")
        source.extractall(export)
    return export


def replace_definition(text, pattern, replacement):
    """Fail when a projected Cargo field has changed shape or appears twice."""
    projected, changes = re.subn(pattern, replacement, text, flags=re.MULTILINE)
    if changes != 1:
        raise ValueError(f"expected one manifest definition matching {pattern}, found {changes}")
    return projected


def project_workspace(export):
    """Keep the workspace settings and select only the shipped packages."""
    manifest = export / "Cargo.toml"
    members = "members = [\n" + "".join(f'    "{member}",\n' for member in MEMBERS) + "]"
    text = replace_definition(manifest.read_text(encoding="utf-8"), r"^members = \[\n(?:[^\n]*\n)*?\]$", members)
    for sdk_patch in ("ws_stream_wasm", "netdev", "netwatch"):
        text = replace_definition(
            text, rf'^{sdk_patch} = \{{ path = "sdk/third_party/{sdk_patch}" \}}\n', ""
        )
    manifest.write_text(text, encoding="utf-8")


def production_manifest(text, member):
    """Keep the package features, production dependencies and serving binaries."""
    sections = re.split(r"(?m)(?=^\[)", text)
    kept = []
    for section in sections:
        header = section.partition("\n")[0]
        if header.endswith("dev-dependencies]") or header in {"[[test]]", "[[example]]", "[[bench]]"}:
            continue
        if header == "[[bin]]" and member == "crates/mp-server":
            continue
        kept.append(section)
    projected = "".join(kept).rstrip() + "\n"
    if member != "crates/mp-server":
        return projected
    projected = replace_definition(
        projected, r'^default = \["miniapp-distribution", "miniapp-sdk-oauth",', 'default = ["diesel-backend",'
    )
    projected = replace_definition(projected, r'^miniapp-distribution = \[[^\n]*\]\n', "")
    projected = replace_definition(projected, r'^miniapp-sdk-oauth = \[[^\n]*\]\n', "")
    projected = replace_definition(projected, r'^mp-miniapp = \{[^\n]*\}\n', "")
    projected = replace_definition(projected, r'^zip = \{[^\n]*\}\n', "")
    projected = replace_definition(projected, r'^\[package\]$', "[package]\nautobins = false")
    # The shared Rust source has cfgs for the platform profile. Cargo still checks all other features.
    return projected + '''
[[bin]]
name = "mp-server"
path = "src/main.rs"

[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(feature, values("miniapp-distribution", "miniapp-sdk-oauth"))'] }
'''


def prepare_build(export, revision):
    """Project release manifests and prune the copied lockfile through Cargo."""
    project_workspace(export)
    for member in MEMBERS:
        manifest = export / member / "Cargo.toml"
        manifest.write_text(production_manifest(manifest.read_text(encoding="utf-8"), member), encoding="utf-8")
    subprocess.run(
        ["cargo", "tree", "-p", "mp-server", "--no-default-features", "--features", "diesel-backend,im"],
        cwd=export,
        stdout=subprocess.DEVNULL,
        check=True,
    )
    (export / "SOURCE_REVISION").write_text(f"{revision}\n")
    (export / "README.md").write_text('''# IM host source bundle

Use Rust 1.96 and a local PostgreSQL development library. Build from this directory.

```sh
cargo build --locked -p mp-server --no-default-features --features diesel-backend,im --bin mp-server
cargo build --locked -p mp-im --features gateway-bin --bin mp-im-gateway
cargo build --locked -p mp-migrate --features im
```

The compatibility host serves the existing device and IM credential APIs. The
standalone gateway serves Wire2. Apply the bundled `core,im` PostgreSQL migrations
with `mp-migrate` before starting either server. The compatibility host reads
`config/`, `locales/` and `casbin/` under `crates/mp-server` when started there.
Supply the deployment's own database, identity, Redis and signing configuration.

Build the standalone gateway image directly from this exported directory.

```sh
docker build --file deploy/staging/im/Dockerfile --tag mp-im-gateway:local .
```

The image runs the gateway as UID/GID 10001 on port 8081. Mount its IM JWT
key and signed Wire2 keyset as deployment inputs readable by that identity.
Configure `DATABASE_URL`,
`REDIS_URL`, `IM_JWT_KEY_FILE`, `MP_WIRE2_SERVER_STATIC_KEYS`,
`MP_WIRE2_SIGNED_KEYSET` and `MP_WIRE2_ENVELOPE_V2_HOSTS` for the target
environment. Point the two URLs at services reachable from the container.
The gateway login uses `ab_im_app` and can switch to `ab_im_worker`.
Give every replica a unique `UPDATES_CLUSTER_NODE_ID`.

```sh
docker run --rm --env-file gateway.env \\
  --mount "type=bind,source=$PWD/keys,target=/run/mp-im,readonly" \\
  --publish 127.0.0.1:8081:8081 mp-im-gateway:local
```

Use paths under `/run/mp-im` in `gateway.env`. Configure `APP_TLS_ENABLED=true`,
`TLS_CERT_PATH` and `TLS_KEY_PATH` to terminate WSS in the gateway. Its readiness
endpoint is `/api/v1/health/ready`.

Use the following build for ScyllaDB, Redis clustering and NATS in the
compatibility host.

```sh
cargo build --locked -p mp-server --no-default-features \\
  --features diesel-backend,im,scylla-backend,redis-cache,mq-nats --bin mp-server
```

Keep the PostgreSQL database for platform identity and credential issuance.
Create the selected ScyllaDB keyspace and apply each file reported by
`sh scripts/migrate/scylla-migrations.sh crates/mp-server/scylla/migrations crates/mp-im/scylla/migrations`.
The list includes the Casbin policy table used at startup. Set `DATABASE_BACKEND=scylla`,
`SCYLLA_CONTACT_POINTS` and `SCYLLA_KEYSPACE` on the compatibility host. Set
`UPDATES_STORAGE_BACKEND=scylla` to use ScyllaDB for Updates as well. The
standalone gateway uses PostgreSQL and Redis.

`SOURCE_REVISION` records the committed source. Workspace manifests select
production targets and the locked dependencies used by this source bundle.
''')


def main():
    """Build a source bundle beside its destination and publish it only on success."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    repo = Path(__file__).resolve().parents[2]
    destination = args.destination.absolute()
    if destination.exists() or destination.is_symlink():
        parser.error(f"destination already exists: {destination}")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
    try:
        with tempfile.TemporaryDirectory(prefix=".im-source-", dir=destination.parent) as staging:
            export = copy_committed_sources(repo, revision, Path(staging))
            prepare_build(export, revision)
            destination.mkdir()
            try:
                export.rename(destination)
            except OSError:
                destination.rmdir()
                raise
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"export failed: {error}\n")
    print(destination)


if __name__ == "__main__":
    main()
