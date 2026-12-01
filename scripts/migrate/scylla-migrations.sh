#!/bin/sh
# List versioned forward migrations in the same order across all supplied roots.
set -eu

if [ "$#" -eq 0 ]; then
  echo 'ScyllaDB migration roots are required' >&2
  exit 2
fi

entries=$(
  for root do
    set -- "$root"/*/up.scylla.cql
    if [ ! -f "$1" ]; then
      printf 'ScyllaDB migration files are missing from %s\n' "$root" >&2
      exit 1
    fi
    for migration do
      version=${migration%/up.scylla.cql}
      printf '%s\t%s\n' "${version##*/}" "$migration"
    done
  done
)
printf '%s\n' "$entries" | LC_ALL=C sort | cut -f2-
