#!/usr/bin/env bash
# Cross-compilation environment for the SDK targets (f6 group 7). Source it, do not run it:
#   source sdk/scripts/toolchain-env.sh
# Every variable is set only when unset and its toolchain exists, so CI or a developer can override any of them.
#   Android: ANDROID_HOME (SDK with ndk;<ver>), ANDROID_NDK_HOME, CC/AR/linker for the four Android ABIs
#   iOS:     DEVELOPER_DIR pointing at Xcode (xcode-select may point at the Command Line Tools)
#   OHOS:    OHOS_NDK_HOME (OpenHarmony native SDK), CC/AR/linker for aarch64 / x86_64 OHOS
#   Java:    JAVA_HOME (JDK 17 for Gradle)
# Works when sourced from bash or zsh (no bash-only indirect expansion).

_mp_first_dir() {
    for d in "$@"; do [[ -d "$d" ]] && { echo "$d"; return; }; done
    return 0
}
# Exports $1=$2 unless $1 already has a value (portable replacement for bash's ${!name}).
_mp_default() { eval "[ -n \"\${$1:-}\" ] || export $1=\"\$2\""; }

# Java
export JAVA_HOME="${JAVA_HOME:-$(_mp_first_dir /opt/homebrew/opt/openjdk@17 /usr/local/opt/openjdk@17)}"
[[ -n "$JAVA_HOME" ]] && export PATH="$JAVA_HOME/bin:$PATH"

# Android
export ANDROID_HOME="${ANDROID_HOME:-$(_mp_first_dir "$HOME/Library/Android/sdk" /opt/homebrew/share/android-commandlinetools)}"
if [[ -z "${ANDROID_NDK_HOME:-}" && -d "${ANDROID_HOME:-/nonexistent}/ndk" ]]; then
  ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$(ls "$ANDROID_HOME/ndk" | sort -V | tail -1)"
  export ANDROID_NDK_HOME
fi
_ndk_bin=""
_ndk_prebuilt="${ANDROID_NDK_HOME:-}/toolchains/llvm/prebuilt"
if [[ -n "${ANDROID_NDK_HOME:-}" && -d "$_ndk_prebuilt" ]]; then
  _ndk_bin="$(find -L "$_ndk_prebuilt" -mindepth 2 -maxdepth 2 -type d -name bin -print -quit)"
fi
if [[ -n "$_ndk_bin" ]]; then
  _api="${MP_ANDROID_API:-24}"
  for _pair in aarch64-linux-android:aarch64-linux-android armv7-linux-androideabi:armv7a-linux-androideabi \
               x86_64-linux-android:x86_64-linux-android i686-linux-android:i686-linux-android; do
    _rust="${_pair%%:*}"; _clang="${_pair##*:}${_api}-clang"
    _env="$(echo "$_rust" | tr '[:lower:]-' '[:upper:]_')"
    _cc_var="CC_$(echo "$_rust" | tr '-' '_')"; _ar_var="AR_$(echo "$_rust" | tr '-' '_')"
    _mp_default "$_cc_var" "$_ndk_bin/$_clang"
    _mp_default "$_ar_var" "$_ndk_bin/llvm-ar"
    _mp_default "CARGO_TARGET_${_env}_LINKER" "$_ndk_bin/$_clang"
  done
fi

# iOS / macOS (xcrun needs the full Xcode for the iphoneos SDK)
if [[ -z "${DEVELOPER_DIR:-}" && -d /Applications/Xcode.app/Contents/Developer ]]; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi

# OpenHarmony
export OHOS_NDK_HOME="${OHOS_NDK_HOME:-$(_mp_first_dir "$HOME/Library/OpenHarmony/sdk/5.0.1/native" "$HOME/Library/OpenHarmony/Sdk/native")}"
if [[ -n "$OHOS_NDK_HOME" ]]; then
  for _t in aarch64-unknown-linux-ohos x86_64-unknown-linux-ohos; do
    _env="$(echo "$_t" | tr '[:lower:]-' '[:upper:]_')"
    _cc_var="CC_$(echo "$_t" | tr '-' '_')"; _ar_var="AR_$(echo "$_t" | tr '-' '_')"
    _mp_default "$_cc_var" "$OHOS_NDK_HOME/llvm/bin/$_t-clang"
    _mp_default "$_ar_var" "$OHOS_NDK_HOME/llvm/bin/llvm-ar"
    _mp_default "CARGO_TARGET_${_env}_LINKER" "$OHOS_NDK_HOME/llvm/bin/$_t-clang"
  done
fi
unset -f _mp_first_dir _mp_default
