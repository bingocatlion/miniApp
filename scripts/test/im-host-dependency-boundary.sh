#!/usr/bin/env bash
# Verify the dependency boundaries of the IM host, platform build and miniapp library.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo_root"

host_deps=$(cargo tree --locked -p mp-server --no-default-features \
    --features diesel-backend,im --edges normal,build --prefix none --format '{p}')
if grep -Eq '^mp-(miniapp|dist) ' <<< "$host_deps"; then
    echo 'IM PostgreSQL host links miniapp distribution crates' >&2
    exit 1
fi
grep -Eq '^diesel ' <<< "$host_deps"
grep -Eq '^mp-im ' <<< "$host_deps"

platform_deps=$(cargo tree --locked -p mp-server --edges normal,build --prefix none --format '{p}')
grep -Eq '^mp-miniapp ' <<< "$platform_deps"
grep -Eq '^mp-dist ' <<< "$platform_deps"

miniapp_deps=$(cargo tree --locked -p mp-miniapp \
    --edges normal,build --prefix none --format '{p}')
if grep -Eq '^mp-(server|im|im-protocol) ' <<< "$miniapp_deps"; then
    echo 'miniapp business library links the IM runtime or server host' >&2
    exit 1
fi
