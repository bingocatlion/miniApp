#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace="$(dirname "$script_dir")"
bindings="$workspace/bindings-wasm"
messaging="$bindings/src/messaging_impl"
adapter="$workspace/../web/apps/im/src/sdk/privateMessaging.ts"

failed=0
for file in "$bindings/README.md" "$bindings/types/index.d.ts" "$bindings/typescript/index.d.ts"; do
    if ! grep -Eq 'get_message_history\(limit: number, peer_user_id: string\)' "$file" ||
        grep -Eq 'get_message_history\(limit(: number)?\)' "$file" ||
        ! grep -Fq 'set_raw_history_diagnostic_enabled' "$file"; then
        printf 'Invalid scoped history or diagnostic documentation: %s\n' "$file" >&2
        failed=1
    fi
done

if ! grep -Fq 'pub fn set_raw_history_diagnostic_enabled' "$messaging/client.rs" ||
    ! grep -Eq 'RAW_HISTORY_DIAGNOSTIC_ENABLED: AtomicBool = AtomicBool::new\(false\)' "$messaging/runtime_state.rs" ||
    ! grep -Fq 'if !raw_history_diagnostic_enabled()' "$messaging/messaging_queries_a.rs"; then
    printf 'Raw history must remain disabled until diagnostic opt-in.\n' >&2
    failed=1
fi

if ! grep -Eq '\.getHistory\(' "$adapter" || grep -Eq '\.get_(message_)?history\(' "$adapter"; then
    printf 'Web IM must use canonical conversation history: %s\n' "$adapter" >&2
    failed=1
fi

if [ "$failed" -ne 0 ]; then exit 1; fi
echo 'check-wasm-history-api-docs: passed'
