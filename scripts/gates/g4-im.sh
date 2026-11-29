#!/usr/bin/env bash
set -euo pipefail

if [[ "$#" != 0 || -t 0 ]]; then
  printf 'Usage: scripts/gates/g4-im.sh < seed-hosts.json\n' >&2
  exit 64
fi

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
exec cargo run --locked --quiet -p mp-sdk-core --features im --example g4_im
