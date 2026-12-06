#!/bin/bash
# Feature / target compile matrix for mp-sdk-core and the SDK bindings (f6 task 2.9).
#
# Covers docs/detailed-design/migration/sdk-fork-plan.md §5 plus the f6 group 2 assertions:
#   - compile rows per target and feature set (REQUIRED rows fail the script);
#   - reverse assertions: builds without `im` must not resolve mp-im-protocol (cargo tree -i);
#   - negative rows: `management-*` on a native target and `e2ee` must fail with their
#     reservation messages (design D4 / D15);
#   - SC-04: the native default feature graph contains no `management*` feature.
# Rows whose target or C toolchain is absent on this host print SKIP (rustup target missing,
# no Android NDK / OHOS NDK / iphoneos SDK). Exit code: 0 when no row FAILED.
#
# Usage: bash sdk/scripts/verify-feature-matrix.sh            (from anywhere)
#        MATRIX_ONLY=<substring> bash ...                      (run matching rows only)
#        MATRIX_TARGET=<host|target-triple> MATRIX_REQUIRED=1 bash ...
#        Required runs fail on missing prerequisites or an empty selection.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
START_TS="$(date +%s)"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

PASS=0
FAIL=0
SKIP=0
FAILED_ROWS=""

log() { echo "[FEATURE-MATRIX] $*"; }

selected() {
    [[ -z "${MATRIX_ONLY:-}" || "$1" == *"${MATRIX_ONLY}"* ]] &&
        [[ -z "${MATRIX_TARGET:-}" || "$2" == "$MATRIX_TARGET" ]]
}

record_pass() { PASS=$((PASS + 1)); log "PASS    $1"; }
record_fail() { FAIL=$((FAIL + 1)); FAILED_ROWS="${FAILED_ROWS}  - $1"$'\n'; log "FAIL    $1"; }
record_skip() {
    if [[ "${MATRIX_REQUIRED:-0}" == 1 ]]; then
        record_fail "$1 ($2)"
    else
        SKIP=$((SKIP + 1))
        log "SKIP    $1 ($2)"
    fi
}

target_installed() {
    [[ "$1" == "host" ]] && return 0
    rustup target list --installed 2>/dev/null | grep -qx "$1"
}

# Prints a reason and returns 1 when the C toolchain a target's build scripts need is absent.
toolchain_missing_reason() {
    case "$1" in
        aarch64-apple-ios)
            xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1 || {
                echo "iphoneos SDK not found (install Xcode)"
                return 0
            }
            ;;
        aarch64-linux-android)
            if [[ -z "${CC_aarch64_linux_android:-}" ]] \
                && ! compgen -c aarch64-linux-android | grep -q clang \
                && [[ -z "${ANDROID_NDK_HOME:-}${ANDROID_NDK_ROOT:-}${NDK_HOME:-}" ]]; then
                echo "Android NDK not found (set ANDROID_NDK_HOME or CC_aarch64_linux_android)"
                return 0
            fi
            ;;
        aarch64-unknown-linux-ohos)
            if [[ -z "${CC_aarch64_unknown_linux_ohos:-}" && -z "${OHOS_NDK_HOME:-}" ]]; then
                echo "OHOS NDK not found (set OHOS_NDK_HOME or CC_aarch64_unknown_linux_ohos)"
                return 0
            fi
            ;;
    esac
    return 1
}

# check NAME TARGET|host -- cargo-args...   (REQUIRED compile row)
check() {
    local name="$1" target="$2"
    shift 3
    selected "$name" "$target" || return 0
    if ! target_installed "$target"; then
        record_skip "$name" "rustup target $target not installed"
        return 0
    fi
    local reason
    if reason="$(toolchain_missing_reason "$target")"; then
        record_skip "$name" "$reason"
        return 0
    fi
    local target_args=()
    [[ "$target" != "host" ]] && target_args=(--target "$target")
    log "RUN     $name: cargo check --locked ${target_args[*]:-} $*"
    if cargo check --locked ${target_args[@]+"${target_args[@]}"} "$@"; then
        record_pass "$name"
    else
        record_fail "$name"
    fi
}

# check_fails NAME EXPECTED_MESSAGE TARGET|host -- cargo-args...   (row that must not compile)
check_fails() {
    local name="$1" expected="$2" target="$3"
    shift 4
    selected "$name" "$target" || return 0
    if ! target_installed "$target"; then
        record_skip "$name" "rustup target $target not installed"
        return 0
    fi
    local target_args=()
    [[ "$target" != "host" ]] && target_args=(--target "$target")
    log "RUN     $name (must fail): cargo check --locked ${target_args[*]:-} $*"
    local out
    if out="$(cargo check --locked ${target_args[@]+"${target_args[@]}"} "$@" 2>&1)"; then
        echo "$out" | tail -5
        record_fail "$name (compiled, expected a compile_error)"
    elif grep -qF "$expected" <<<"$out"; then
        record_pass "$name"
    else
        echo "$out" | tail -20
        record_fail "$name (failed without the expected message: $expected)"
    fi
}

# no_im_protocol NAME TARGET|host PACKAGE -- cargo-tree-args...   (reverse assertion)
no_im_protocol() {
    local name="$1" target="$2" package="$3"
    shift 4
    selected "$name" "$target" || return 0
    if ! target_installed "$target"; then
        record_skip "$name" "rustup target $target not installed"
        return 0
    fi
    local target_args=()
    [[ "$target" != "host" ]] && target_args=(--target "$target")
    log "RUN     $name: cargo tree --locked -p $package ${target_args[*]:-} $* -i mp-im-protocol"
    local out status
    out="$(cargo tree --locked --color never -q -p "$package" ${target_args[@]+"${target_args[@]}"} "$@" -i mp-im-protocol 2>&1)"
    status=$?
    if grep -qxF 'error: package ID specification `mp-im-protocol` did not match any packages' <<<"$out" ||
        [[ $status -eq 0 && -z "$out" ]]; then
        record_pass "$name"
    else
        echo "$out" | head -20
        record_fail "$name (could not verify that mp-im-protocol is absent)"
    fi
}

WASM=wasm32-unknown-unknown
log "repo: ${REPO_DIR}"
cd "${REPO_DIR}" || exit 1
df -h / | tail -1 | sed 's/^/[FEATURE-MATRIX] disk: /'

# wasm C toolchain (sqlite-wasm rows) — keep the upstream helper when present.
if [[ "${MATRIX_TARGET:-$WASM}" == "$WASM" && -f "$SCRIPT_DIR/setup-wasm-toolchain.sh" ]]; then
    # shellcheck source=/dev/null
    source "$SCRIPT_DIR/setup-wasm-toolchain.sh"
    if declare -f setup_wasm_toolchain >/dev/null 2>&1; then
        setup_wasm_toolchain || log "WARN wasm C toolchain auto-setup failed"
    fi
fi

NON_IM_CORE="file,media,store,updates,request"

# ---- core, host ----------------------------------------------------------------------------
check "core/host/default" host -- -p mp-sdk-core
check "core/host/minimal-native-tls" host -- -p mp-sdk-core --no-default-features --features native-tls
check "core/host/minimal-rustls-tls" host -- -p mp-sdk-core --no-default-features --features rustls-tls
check "core/host/file-only" host -- -p mp-sdk-core --no-default-features --features file,native-tls
check "core/host/updates-only" host -- -p mp-sdk-core --no-default-features --features updates,native-tls
check "core/host/im+im-group+p2p+animation" host -- -p mp-sdk-core --features im,im-group,p2p,animation
check "core/host/im+client-storage-redb" host -- -p mp-sdk-core --no-default-features --features native-tls,client-storage-redb
check "core/host/im+client-storage-sqlite" host -- -p mp-sdk-core --no-default-features --features native-tls,client-storage-sqlite

# ---- core, mobile / Harmony (non-IM host SDK sets) ------------------------------------------
check "core/android" aarch64-linux-android -- -p mp-sdk-core --no-default-features --features "$NON_IM_CORE,bundled-sqlite,rustls-tls"
check "core/ios" aarch64-apple-ios -- -p mp-sdk-core --no-default-features --features "$NON_IM_CORE,rustls-tls"
check "core/ohos" aarch64-unknown-linux-ohos -- -p mp-sdk-core --no-default-features --features "$NON_IM_CORE,bundled-sqlite,rustls-tls"

# ---- core, wasm ------------------------------------------------------------------------------
check "core/wasm/console-dev" "$WASM" -- -p mp-sdk-core --no-default-features --features management-dev,js
check "core/wasm/console-tenant" "$WASM" -- -p mp-sdk-core --no-default-features --features management-tenant,js
check "core/wasm/console-ops" "$WASM" -- -p mp-sdk-core --no-default-features --features management-ops,js
check "core/wasm/management-all" "$WASM" -- -p mp-sdk-core --no-default-features --features management,js
check "core/wasm/host-im" "$WASM" -- -p mp-sdk-core --no-default-features --features "$NON_IM_CORE,im,client-storage-indexeddb,js"
check "core/wasm/host-non-im" "$WASM" -- -p mp-sdk-core --no-default-features --features "$NON_IM_CORE,indexeddb,js"

# ---- negative rows ---------------------------------------------------------------------------
for surface in management-dev management-tenant management-ops; do
    check_fails "core/host/$surface-must-fail" "management-* features are wasm32-only" host -- -p mp-sdk-core --no-default-features --features "$surface"
done
check_fails "core/host/e2ee-must-fail" "feature \`e2ee\` is reserved until MVP5 (D15)" host -- -p mp-sdk-core --features e2ee

# ---- reverse assertions: non-IM builds do not link mp-im-protocol ----------------------------
no_im_protocol "tree/host/default" host mp-sdk-core --
no_im_protocol "tree/host/non-im" host mp-sdk-core -- --no-default-features --features "$NON_IM_CORE"
no_im_protocol "tree/android/non-im" aarch64-linux-android mp-sdk-core -- --no-default-features --features "$NON_IM_CORE"
no_im_protocol "tree/ios/non-im" aarch64-apple-ios mp-sdk-core -- --no-default-features --features "$NON_IM_CORE"
no_im_protocol "tree/ohos/non-im" aarch64-unknown-linux-ohos mp-sdk-core -- --no-default-features --features "$NON_IM_CORE"
no_im_protocol "tree/wasm/non-im" "$WASM" mp-sdk-core -- --no-default-features --features "$NON_IM_CORE,indexeddb,js"
no_im_protocol "tree/wasm/console-dev" "$WASM" mp-sdk-core -- --no-default-features --features management-dev,js
# Control: the assertion must see mp-im-protocol when `im` is on.
if selected "tree/host/im-control" host; then
    if cargo tree --locked -q -p mp-sdk-core --features im -i mp-im-protocol 2>/dev/null | grep -q '^mp-im-protocol'; then
        record_pass "tree/host/im-control"
    else
        record_fail "tree/host/im-control (im build does not show mp-im-protocol)"
    fi
fi
# F6 10.1 exercises the optional carrier on both sides of the target boundary.
if selected "tree/p2p-carrier" host; then
    carrier_args=(--locked -p mp-sdk-core --no-default-features --features p2p-iroh,updates --prefix none -e normal)
    if native_tree="$(cargo tree "${carrier_args[@]}")" &&
        wasm_tree="$(cargo tree "${carrier_args[@]}" --target "$WASM")" &&
        grep -q '^iroh v' <<<"$native_tree" &&
        ! grep -q '^iroh v' <<<"$wasm_tree"; then
        record_pass "tree/p2p-carrier"
    else
        record_fail "tree/p2p-carrier (expected iroh only on native)"
    fi
fi
# SC-04: native default feature graph has no management feature.
if selected "tree/host/no-management (SC-04)" host; then
    if ! native_features="$(cargo tree --locked -q -p mp-sdk-core -e features -i mp-sdk-core 2>&1)"; then
        printf '%s\n' "$native_features"
        record_fail "tree/host/no-management (SC-04): Cargo could not resolve the feature graph"
    elif grep -Eq 'mp-sdk-core feature "management(-dev|-tenant|-ops)?"' <<<"$native_features"; then
        record_fail "tree/host/no-management (SC-04): a management feature is enabled"
    else
        record_pass "tree/host/no-management (SC-04)"
    fi
fi

# ---- bindings --------------------------------------------------------------------------------
check "bindings-ffi/host/default" host -- -p mp-sdk-ffi
check "bindings-ffi/host/non-im" host -- -p mp-sdk-ffi --no-default-features --features host,rustls-tls
no_im_protocol "tree/bindings-ffi/host/non-im" host mp-sdk-ffi -- --no-default-features --features host,rustls-tls
check "bindings-ffi/host/im-only" host -- -p mp-sdk-ffi --no-default-features --features native-tls,im
check "bindings-ffi/host/im-group" host -- -p mp-sdk-ffi --no-default-features --features host,native-tls,im-group
check_fails "bindings-ffi/host/e2ee-must-fail" "feature \`e2ee\` is reserved until MVP5 (D15)" host -- -p mp-sdk-ffi --features e2ee
check "bindings-ffi/host/client-storage-redb" host -- -p mp-sdk-ffi --no-default-features --features native-tls,client-storage-redb
check "bindings-ffi/host/client-storage-sqlite" host -- -p mp-sdk-ffi --no-default-features --features native-tls,client-storage-sqlite
check "bindings-ffi/android" aarch64-linux-android -- -p mp-sdk-ffi --no-default-features --features android,host,im-group,animation
check "bindings-ffi/ios" aarch64-apple-ios -- -p mp-sdk-ffi
check "bindings-wasm/default" "$WASM" -- -p mp-sdk-wasm
check "bindings-wasm/host-non-im" "$WASM" -- -p mp-sdk-wasm --no-default-features --features host,js,single-threaded
no_im_protocol "tree/bindings-wasm/host-non-im" "$WASM" mp-sdk-wasm -- --no-default-features --features host,js,single-threaded
check "bindings-wasm/host-im" "$WASM" -- -p mp-sdk-wasm --no-default-features --features host,js,single-threaded,client-storage-indexeddb
check "bindings-wasm/js+indexeddb+client-storage-indexeddb" "$WASM" -- -p mp-sdk-wasm --no-default-features --features js,indexeddb,client-storage-indexeddb,single-threaded
for console in console-dev console-tenant console-ops; do
    check "bindings-wasm/$console" "$WASM" -- -p mp-sdk-wasm --no-default-features --features "$console"
    no_im_protocol "tree/bindings-wasm/$console" "$WASM" mp-sdk-wasm -- --no-default-features --features "$console"
done
END_TS="$(date +%s)"
if [[ "${MATRIX_REQUIRED:-0}" == 1 && $((PASS + FAIL)) -eq 0 ]]; then
    record_fail "no matrix rows matched the requested target and filter"
fi
log "summary: ${PASS} passed, ${FAIL} failed, ${SKIP} skipped in $((END_TS - START_TS))s"
if [[ $FAIL -ne 0 ]]; then
    log "failed rows:"
    printf '%s' "$FAILED_ROWS"
    exit 1
fi
exit 0
