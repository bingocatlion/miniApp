#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../../.." && pwd)"
auth_source="${repo_root}/sdk-workspace/bindings-wasm/src/auth.rs"
harness_source="${repo_root}/sdk-workspace/bindings-wasm/examples/real-backend-web-harness.mjs"

test -f "${auth_source}"
test -f "${harness_source}"

# The public WASM binding must not turn logout into a local-only cleanup. It
# must call the authenticated Backend route and retain tokens on a failed call.
logout_body="$(sed -n '/pub fn logout/,/^    }$/p' "${auth_source}")"
grep -F 'post(format!("{}/api/v1/auth/logout", endpoint))' <<<"${logout_body}"
grep -F '.header("Authorization", format!("Bearer {}", access_token))' <<<"${logout_body}"
grep -F 'if !status.is_success()' <<<"${logout_body}"
grep -F 'format!("Logout failed with status {}", status.as_u16())' <<<"${logout_body}"
grep -F 'auth.token = None;' <<<"${logout_body}"
grep -F 'auth.refresh_token = None;' <<<"${logout_body}"
grep -F 'auth.authenticated = false;' <<<"${logout_body}"

# The browser smoke uses a WebSocket endpoint for messaging. Logout is HTTP,
# so it needs an independently supplied API endpoint and an actual seeded JWT.
grep -F "authApiEndpoint: process.env.AUTH_API_ENDPOINT || envRequired('WASM_API_ENDPOINT')" "${harness_source}"
grep -F "authAccessToken: process.env.AUTH_ACCESS_TOKEN || ''" "${harness_source}"
grep -F "harnessPort: Number.parseInt(process.env.WASM_HARNESS_PORT || '', 10)" "${harness_source}"
grep -F "fetchDiagnostics: process.env.WASM_FETCH_DIAGNOSTICS === '1'" "${harness_source}"
grep -F "initTimeoutMs: timeoutMsFor(" "${harness_source}"
grep -F "'WASM_WEB_HARNESS_INIT_TIMEOUT_MS'" "${harness_source}"
grep -F 'Number(config.initTimeoutMs || operationTimeoutMs)' "${harness_source}"
grep -F 'installFetchDiagnostics(config)' "${harness_source}"
grep -F "report('fetch:logout:request'" "${harness_source}"
grep -F "report('fetch:logout:error'" "${harness_source}"
grep -F "report('fetch:logout:probe'" "${harness_source}"
grep -F "server.listen(Number.isInteger(config.harnessPort) && config.harnessPort > 0 ? config.harnessPort : 0, '127.0.0.1', resolve)" "${harness_source}"
grep -F 'new wasm.AuthManager(config.authApiEndpoint)' "${harness_source}"
grep -F "config.mode === 'public_logout_success'" "${harness_source}"
grep -F "config.mode === 'public_logout_503'" "${harness_source}"
grep -F "await withTimeout('public logout', auth.logout())" "${harness_source}"
grep -F "await withTimeout('public logout expected 503', auth.logout())" "${harness_source}"
grep -F "if (result.mode === 'public_logout_success')" "${harness_source}"
grep -F "wasm_real_backend_public_logout_success_harness ok" "${harness_source}"
grep -F "if (result.mode === 'public_logout_503')" "${harness_source}"
grep -F "wasm_real_backend_public_logout_503_harness ok" "${harness_source}"

echo "wasm auth logout contract passed"
