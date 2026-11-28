#!/usr/bin/env bash
# F5 G3 live IM credential, handshake and delivery check.
set -euo pipefail

if [[ "$#" != 0 || -t 0 ]]; then
  printf 'Usage: scripts/gates/g3-im.sh < seed-devices.json\n' >&2
  exit 64
fi

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
exec cargo run --locked --quiet -p mp-sdk-core --features im --example g3_im
