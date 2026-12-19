#!/usr/bin/env bash
# MF-05 portable reference checks using the same vectors as the Rust implementation.
set -euo pipefail

script_dir="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$script_dir/../../.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

node --experimental-strip-types "$script_dir/check.mts" \
  "$root/docs/contracts/fixtures/manifest-bucketing-vectors.json" > "$scratch/vectors.tsv"
echo 'TypeScript matched the 20 MF-05 vectors'
swift "$script_dir/check.swift" < "$scratch/vectors.tsv"
kotlinc "$script_dir/Check.kt" -d "$scratch/kotlin"
kotlin -classpath "$scratch/kotlin" CheckKt < "$scratch/vectors.tsv"
