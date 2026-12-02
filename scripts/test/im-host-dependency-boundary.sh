#!/usr/bin/env bash
# Verify the production dependencies of the IM migration profiles and platform build.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo_root"

# Include build dependencies and exclude test-only dependencies for every profile.
production_tree() {
    cargo tree --locked "$@" --edges normal,build --prefix none --format '{p}'
}

# Show every forbidden package so that a broken edge can be traced from the profile.
reject_dependencies() {
    local profile=$1 pattern=$2 graph=$3 violations
    if violations=$(grep -E "$pattern" <<< "$graph"); then
        printf '%s links incompatible packages:\n%s\n' "$profile" "$violations" >&2
        exit 1
    fi
}

platform_packages='^mp-(miniapp|dist|sdk)(-[^ ]+)? '
host_deps=$(production_tree -p mp-server --no-default-features --features diesel-backend,im)
reject_dependencies 'IM PostgreSQL host' "$platform_packages" "$host_deps"
grep -Eq '^diesel ' <<< "$host_deps"
grep -Eq '^mp-im ' <<< "$host_deps"

gateway_deps=$(production_tree -p mp-im --no-default-features --features gateway-bin)
reject_dependencies 'standalone IM gateway' "^mp-server |$platform_packages" "$gateway_deps"
grep -Eq '^mp-im-protocol ' <<< "$gateway_deps"
grep -Eq '^mp-migrations ' <<< "$gateway_deps"

combined_deps=$(production_tree -p mp-server -p mp-im --no-default-features \
    --features mp-server/diesel-backend,mp-server/im,mp-im/gateway-bin)
reject_dependencies 'combined IM workspace' "$platform_packages" "$combined_deps"
grep -Eq '^mp-server ' <<< "$combined_deps"
grep -Eq '^mp-im-protocol ' <<< "$combined_deps"

platform_deps=$(production_tree -p mp-server)
grep -Eq '^mp-miniapp ' <<< "$platform_deps"
grep -Eq '^mp-dist ' <<< "$platform_deps"

miniapp_server_deps=$(production_tree -p mp-server --no-default-features \
    --features miniapp-distribution,miniapp-sdk-oauth)
reject_dependencies 'standalone miniapp platform' '^mp-im(-[^ ]+)? ' "$miniapp_server_deps"
grep -Eq '^mp-miniapp ' <<< "$miniapp_server_deps"
grep -Eq '^mp-dist ' <<< "$miniapp_server_deps"

miniapp_deps=$(production_tree -p mp-miniapp --features sdk-oauth-postgres)
reject_dependencies 'miniapp business library' '^mp-(server|im|im-protocol) ' "$miniapp_deps"
grep -Eq '^diesel ' <<< "$miniapp_deps"
