#!/usr/bin/env bash

backend_native_deps_ready() {
  command -v protoc >/dev/null 2>&1 &&
    command -v pkg-config >/dev/null 2>&1 &&
    pkg-config --exists mysqlclient &&
    pkg-config --exists libpq &&
    pkg-config --exists sqlite3
}

backend_clang_ready() {
  command -v clang >/dev/null 2>&1
}

configure_apt_mirror() {
  local apt_mirror="${APT_MIRROR:-}"
  local apt_security_mirror="${APT_SECURITY_MIRROR:-}"

  if [[ -z "${apt_mirror}" && -z "${apt_security_mirror}" ]]; then
    return 0
  fi

  if [[ -f /etc/apt/sources.list ]]; then
    if [[ -n "${apt_mirror}" ]]; then
      sed -i "s|http://deb.debian.org/debian|${apt_mirror}|g" /etc/apt/sources.list
      sed -i "s|https://deb.debian.org/debian|${apt_mirror}|g" /etc/apt/sources.list
    fi
    if [[ -n "${apt_security_mirror}" ]]; then
      sed -i "s|http://security.debian.org/debian-security|${apt_security_mirror}|g" /etc/apt/sources.list
      sed -i "s|https://security.debian.org/debian-security|${apt_security_mirror}|g" /etc/apt/sources.list
    fi
  fi

  if [[ -f /etc/apt/sources.list.d/debian.sources ]]; then
    if [[ -n "${apt_mirror}" ]]; then
      sed -i "s|http://deb.debian.org/debian|${apt_mirror}|g" /etc/apt/sources.list.d/debian.sources
      sed -i "s|https://deb.debian.org/debian|${apt_mirror}|g" /etc/apt/sources.list.d/debian.sources
    fi
    if [[ -n "${apt_security_mirror}" ]]; then
      sed -i "s|http://security.debian.org/debian-security|${apt_security_mirror}|g" /etc/apt/sources.list.d/debian.sources
      sed -i "s|https://security.debian.org/debian-security|${apt_security_mirror}|g" /etc/apt/sources.list.d/debian.sources
    fi
  fi
}

apt_update_with_retries() {
  local attempt
  for attempt in 1 2 3; do
    if apt-get update >/dev/null; then
      return 0
    fi
    echo "apt-get update failed on attempt ${attempt}; retrying..." >&2
    sleep "$((attempt * 2))"
  done
  echo "apt-get update failed after retries. Set APT_MIRROR/APT_SECURITY_MIRROR or use a RUST_IMAGE with Backend native build dependencies preinstalled." >&2
  return 1
}

ensure_backend_native_deps() {
  local require_clang="${1:-false}"
  if backend_native_deps_ready && { [[ "${require_clang}" != "true" ]] || backend_clang_ready; }; then
    return 0
  fi

  if ! command -v apt-get >/dev/null 2>&1; then
    echo "Missing native build dependencies and apt-get is unavailable in RUST_IMAGE." >&2
    exit 1
  fi

  configure_apt_mirror
  apt_update_with_retries

  local packages=(
    default-libmysqlclient-dev
    libpq-dev
    libsqlite3-dev
    pkg-config
    protobuf-compiler
  )
  if [[ "${require_clang}" == "true" ]]; then
    packages=(clang libclang-dev "${packages[@]}")
  fi

  apt-get install -y --no-install-recommends "${packages[@]}" >/dev/null
}
