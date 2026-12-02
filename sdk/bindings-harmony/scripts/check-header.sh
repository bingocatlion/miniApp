#!/usr/bin/env bash
# Drift check for include/mp_sdk.h (f7 task 4.2), the `cbindgen --verify` gate.
#   scripts/check-header.sh           verify: exit 1 when the committed header differs from cbindgen output
#   scripts/check-header.sh --write   regenerate the header
# Needs cbindgen (`cargo install --locked cbindgen`).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
core="$here/../c-abi-core"
header="$here/include/mp_sdk.h"
command -v cbindgen >/dev/null || { echo "cbindgen not found: cargo install --locked cbindgen" >&2; exit 2; }
# cbindgen.toml only parses the C ABI crate. Resolving unrelated workspace dependencies
# would require packages for platforms that cannot change this header.
metadata="$(mktemp)"
trap 'rm "$metadata"' EXIT
cargo metadata --no-deps --format-version 1 --manifest-path "$core/Cargo.toml" > "$metadata"
if [[ "${1:-}" == "--write" ]]; then
  cbindgen -q --metadata "$metadata" --config "$here/cbindgen.toml" --output "$header" "$core"
  echo "wrote $header"
  exit 0
fi
# cbindgen --verify exits non-zero (and leaves the file untouched) when the output would change.
if cbindgen -q --metadata "$metadata" --config "$here/cbindgen.toml" --output "$header" --verify "$core"; then
  echo "mp_sdk.h up to date"
else
  echo "mp_sdk.h drifted from sdk/c-abi-core: run $0 --write and commit the result" >&2
  exit 1
fi
