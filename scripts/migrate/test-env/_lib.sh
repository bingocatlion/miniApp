#!/usr/bin/env bash
# Shared helpers for the test-env client wrappers (sourced, not executed).
# The wrappers are put on PATH by `scripts/migrate/test-env.sh run`; they prefer a real host client and only fall
# back to running the client inside the throwaway container named by MP_TEST_ENV_*_CONTAINER.

# real_bin <name>: print the first <name> on PATH that is not one of these wrappers (empty when none).
real_bin() {
  local self_dir p
  self_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  IFS=: read -r -a dirs <<<"${PATH}"
  for p in "${dirs[@]}"; do
    [[ -z "${p}" || "$(cd "${p}" 2>/dev/null && pwd)" == "${self_dir}" ]] && continue
    if [[ -x "${p}/$1" ]]; then echo "${p}/$1"; return 0; fi
  done
  return 0
}

# need_container <var>: abort unless the container variable exported by test-env.sh is set.
need_container() {
  if [[ -z "${!1:-}" ]]; then
    echo "[test-env] $1 is not set; run inside 'scripts/migrate/test-env.sh run -- ...'" >&2; exit 127
  fi
}

# docker_tty_flags: -t only when stdin is a terminal, so pipes and heredocs work.
docker_tty_flags() { if [[ -t 0 ]]; then echo "-it"; else echo "-i"; fi; }
