#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
PROTOCOL_SERVER="${REPO_ROOT}/backend/src/messaging/protocol_server.rs"
MESSAGES="${REPO_ROOT}/backend/src/messaging/messages_stub_handlers.rs"
MISC="${REPO_ROOT}/backend/src/messaging/misc_stub_handlers.rs"

! rg -q 'register_messages_stub_handlers|register_misc_stub_handlers' \
  "${PROTOCOL_SERVER}" "${MESSAGES}" "${MISC}"
rg -q 'register_messages_unsupported_handlers' "${PROTOCOL_SERVER}" "${MESSAGES}"
rg -q 'register_misc_unsupported_handlers' "${PROTOCOL_SERVER}" "${MISC}"

echo "production unsupported registrars use explicit names"
