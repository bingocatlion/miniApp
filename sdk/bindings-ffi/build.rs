use std::{env, path::PathBuf};

#[allow(dead_code)]
mod udl_filter {
    include!("src/udl_filter.rs");
}

fn emit_build_note(message: &str) {
    if env::var_os("MP_SDK_VERBOSE_BUILD").is_some() {
        println!("cargo:warning={}", message);
    }
}

fn main() {
    // Platform-specific workarounds
    setup_x86_64_android_workaround();
    setup_watchos_simulator_workaround();
    setup_final_ffmpeg_link_deps();

    // Generate UniFFI scaffolding from the comprehensive UDL, filtered by cargo features
    // (`im`, `p2p`, `animation` sections; see src/udl_filter.rs).
    let enabled: std::collections::BTreeSet<&str> = udl_filter::FILTERED_FEATURES
        .into_iter()
        .filter(|name| {
            env::var_os(format!("CARGO_FEATURE_{}", name.to_ascii_uppercase())).is_some()
        })
        .collect();
    let udl_source = std::fs::read_to_string("./src/api.udl").expect("read src/api.udl");
    let filtered_udl = udl_filter::filter_udl(&udl_source, &enabled).expect("api.udl markers");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let filtered_path = out_dir.join("api.udl");
    std::fs::write(&filtered_path, filtered_udl).expect("write filtered api.udl");
    emit_build_note(&format!("api.udl filtered (enabled features: {enabled:?})"));
    // The filtered copy lives in OUT_DIR (outside the crate), so name the crate explicitly.
    uniffi::generate_scaffolding_for_crate(
        filtered_path.to_str().expect("utf-8 OUT_DIR"),
        "mp_sdk_ffi",
    )
    .expect("Building the UDL file failed");

    // Generate version information
    generate_version_info();

    // Set up rerun conditions
    println!("cargo:rerun-if-changed=src/api.udl");
    println!("cargo:rerun-if-changed=src/udl_filter.rs");
    println!("cargo:rerun-if-changed=uniffi.toml");
    println!("cargo:rerun-if-changed=build.rs");

    // Additional rerun conditions for core dependencies
    println!("cargo:rerun-if-changed=../core/src/lib.rs");
    println!("cargo:rerun-if-changed=../core/src/auth.rs");
    println!("cargo:rerun-if-changed=../core/src/file_client.rs");
    println!("cargo:rerun-if-changed=../core/src/messaging_client.rs");
    println!("cargo:rerun-if-changed=../core/src/error.rs");
    println!("cargo:rerun-if-changed=../core/src/config.rs");
}

/// Re-emit FFmpeg's external static codec dependencies for final FFI artifacts.
///
/// The core crate links FFmpeg, but iOS demo builds consume the final
/// `staticlib`/`cdylib` emitted by this crate. Static FFmpeg archives that were
/// configured with external encoders (for example libx264) still contain
/// unresolved symbols until the final link step, so the final artifact must
/// also name those external codec archives explicitly.
fn setup_final_ffmpeg_link_deps() {
    if env::var_os("CARGO_FEATURE_FFMPEG_LINKED").is_none() {
        return;
    }

    println!("cargo:rerun-if-env-changed=MP_FFMPEG_ROOT");

    let root =
        env::var("MP_FFMPEG_ROOT").unwrap_or_else(|_| "/Volumes/KIOXIA/Mp/ffmpeg_lib".to_string());
    let target = match env::var("TARGET") {
        Ok(target) => target,
        Err(_) => return,
    };
    let Some(lib_dir) = ffmpeg_lib_dir(PathBuf::from(root), &target) else {
        return;
    };

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in ["x264", "x265", "vpx"] {
        if lib_dir.join(format!("lib{lib}.a")).is_file() {
            println!("cargo:rustc-link-lib=static={lib}");
        }
    }
}

fn ffmpeg_lib_dir(root: PathBuf, target: &str) -> Option<PathBuf> {
    let relative = if target == "aarch64-linux-android" {
        "android/lib/arm64-v8a"
    } else if target == "armv7-linux-androideabi" {
        "android/lib/armeabi-v7a"
    } else if target == "x86_64-linux-android" {
        "android/lib/x86_64"
    } else if target == "i686-linux-android" {
        "android/lib/x86"
    } else if target == "aarch64-apple-ios" {
        "ios/arm64/lib"
    } else if target == "aarch64-apple-ios-sim" {
        "ios/arm64-simulator/lib"
    } else if target == "x86_64-apple-ios" {
        "ios/x86/lib"
    } else if target == "aarch64-apple-darwin" {
        "macos/arm64/lib"
    } else if target == "x86_64-apple-darwin" {
        "macos/x86_64/lib"
    } else if target == "x86_64-unknown-linux-gnu" {
        "linux/lib"
    } else if target.contains("windows") {
        "windows/lib"
    } else {
        return None;
    };

    let dir = root.join(relative);
    dir.exists().then_some(dir)
}

/// Setup workaround for Android x86_64 compiler bug
///
/// This addresses a known issue with the Android NDK x86_64 toolchain
/// where certain runtime libraries are not automatically linked.
///
/// Requirements: 2.6 - Android bindings SHALL handle x86_64 Android compiler bug workaround
fn setup_x86_64_android_workaround() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").ok();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").ok();

    if target_arch.as_deref() == Some("x86_64") && target_os.as_deref() == Some("android") {
        emit_build_note("Applying x86_64 Android workaround");

        // Try multiple approaches to find and link the required runtime library
        if let Some(ndk_path) = find_android_ndk() {
            if let Some(clang_version) = get_clang_version_from_ndk(&ndk_path) {
                let lib_paths = vec![
                    format!(
                        "{}/toolchains/llvm/prebuilt/linux-x86_64/lib/clang/{}/lib/linux/",
                        ndk_path, clang_version
                    ),
                    format!(
                        "{}/toolchains/llvm/prebuilt/darwin-x86_64/lib/clang/{}/lib/linux/",
                        ndk_path, clang_version
                    ),
                    format!(
                        "{}/toolchains/llvm/prebuilt/windows-x86_64/lib/clang/{}/lib/linux/",
                        ndk_path, clang_version
                    ),
                ];

                for lib_path in lib_paths {
                    if PathBuf::from(&lib_path).exists() {
                        println!("cargo:rustc-link-search={}", lib_path);
                        println!("cargo:rustc-link-lib=static=clang_rt.builtins-x86_64-android");
                        emit_build_note(&format!(
                            "Applied x86_64 Android workaround using path: {}",
                            lib_path
                        ));
                        break;
                    }
                }
            }
        }

        // Fallback: try to use CC environment variable
        if let Ok(cc_path) = env::var("CC_x86_64-linux-android") {
            if let Some(toolchain_path) = PathBuf::from(&cc_path).ancestors().nth(2) {
                if let Some(toolchain_str) = toolchain_path.to_str() {
                    let clang_version =
                        get_clang_version_from_cc(&cc_path).unwrap_or_else(|| "14".to_string());
                    let lib_path =
                        format!("{}/lib/clang/{}/lib/linux/", toolchain_str, clang_version);

                    if PathBuf::from(&lib_path).exists() {
                        println!("cargo:rustc-link-search={}", lib_path);
                        println!("cargo:rustc-link-lib=static=clang_rt.builtins-x86_64-android");
                        emit_build_note(&format!(
                            "Applied x86_64 Android workaround using CC path: {}",
                            lib_path
                        ));
                    }
                }
            }
        }
    }
}

/// Setup workaround for watchOS simulator CoreFoundation linking issue
///
/// This addresses a linking issue on watchOS simulator where CoreFoundation
/// framework is not automatically linked.
///
/// Requirements: 3.7 - iOS bindings SHALL handle watchOS simulator CoreFoundation linking issues
fn setup_watchos_simulator_workaround() {
    let target = env::var("TARGET").ok();
    if target
        .as_deref()
        .map(|t| t.contains("watchos") && t.contains("sim"))
        .unwrap_or(false)
    {
        emit_build_note("Applying watchOS simulator workaround");
        println!("cargo:rustc-link-arg=-framework");
        println!("cargo:rustc-link-arg=CoreFoundation");

        // Additional frameworks that might be needed
        println!("cargo:rustc-link-arg=-framework");
        println!("cargo:rustc-link-arg=Foundation");
    }
}

/// Find Android NDK installation path
fn find_android_ndk() -> Option<String> {
    // Try environment variables in order of preference
    let env_vars = ["ANDROID_NDK_ROOT", "ANDROID_NDK_HOME", "NDK_HOME"];

    for var in &env_vars {
        if let Ok(path) = env::var(var) {
            if PathBuf::from(&path).exists() {
                return Some(path);
            }
        }
    }

    // Try common installation paths
    let common_paths = [
        "/opt/android-ndk",
        "/usr/local/android-ndk",
        "/Android/Sdk/ndk-bundle",
        "~/Android/Sdk/ndk-bundle",
        "~/Library/Android/sdk/ndk-bundle",
    ];

    for path in &common_paths {
        let expanded_path = if path.starts_with("~/") {
            if let Ok(home) = env::var("HOME") {
                path.replace("~", &home)
            } else {
                continue;
            }
        } else {
            path.to_string()
        };

        if PathBuf::from(&expanded_path).exists() {
            return Some(expanded_path);
        }
    }

    None
}

/// Get Clang version from Android NDK
fn get_clang_version_from_ndk(ndk_path: &str) -> Option<String> {
    use std::process::Command;

    let clang_paths = [
        format!(
            "{}/toolchains/llvm/prebuilt/linux-x86_64/bin/clang",
            ndk_path
        ),
        format!(
            "{}/toolchains/llvm/prebuilt/darwin-x86_64/bin/clang",
            ndk_path
        ),
        format!(
            "{}/toolchains/llvm/prebuilt/windows-x86_64/bin/clang.exe",
            ndk_path
        ),
    ];

    for clang_path in &clang_paths {
        if PathBuf::from(clang_path).exists() {
            if let Ok(output) = Command::new(clang_path).arg("--version").output() {
                if let Ok(version_output) = String::from_utf8(output.stdout) {
                    return parse_clang_version(&version_output);
                }
            }
        }
    }

    None
}

/// Get Clang version from CC environment variable
fn get_clang_version_from_cc(cc_path: &str) -> Option<String> {
    use std::process::Command;

    if let Ok(output) = Command::new(cc_path).arg("--version").output() {
        if let Ok(version_output) = String::from_utf8(output.stdout) {
            return parse_clang_version(&version_output);
        }
    }

    None
}

/// Parse Clang version from version output
fn parse_clang_version(version_output: &str) -> Option<String> {
    // Parse version from output like "clang version 14.0.6"
    for line in version_output.lines() {
        if line.starts_with("clang version") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                let version = parts[2];
                // Extract major version
                if let Some(major) = version.split('.').next() {
                    return Some(major.to_string());
                }
            }
        }
    }

    None
}

/// Generate version information for the build
///
/// This creates environment variables that can be used at runtime
/// to provide version and build information.
fn generate_version_info() {
    // Try to get Git SHA
    let git_sha = get_git_sha().unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=VERGEN_GIT_SHA={}", git_sha);

    // Set build timestamp
    let build_timestamp = chrono::Utc::now().to_rfc3339();
    println!("cargo:rustc-env=BUILD_TIMESTAMP={}", build_timestamp);

    // Set build target information
    if let Ok(target) = env::var("TARGET") {
        println!("cargo:rustc-env=BUILD_TARGET={}", target);
    }

    // Set build profile
    if let Ok(profile) = env::var("PROFILE") {
        println!("cargo:rustc-env=BUILD_PROFILE={}", profile);

        // Enable LTO for release builds
        if profile == "release" {
            println!("cargo:rustc-link-arg=-flto");
            emit_build_note("Enabled LTO for release build");
        }
    }

    // Set UniFFI version for debugging
    println!(
        "cargo:rustc-env=UNIFFI_VERSION={}",
        env!("CARGO_PKG_VERSION")
    );

    // Platform-specific optimizations
    apply_platform_build_optimizations();
}

/// Apply platform-specific build optimizations
fn apply_platform_build_optimizations() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").ok();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").ok();

    match (target_os.as_deref(), target_arch.as_deref()) {
        (Some("android"), _) => {
            // Android-specific optimizations
            println!("cargo:rustc-link-arg=-Wl,--gc-sections"); // Remove unused sections
            println!("cargo:rustc-link-arg=-Wl,--strip-all"); // Strip symbols
            emit_build_note("Applied Android build optimizations");
        }
        (Some("ios"), _) | (Some("macos"), _) => {
            // iOS/macOS-specific optimizations (use Apple linker flags)
            println!("cargo:rustc-link-arg=-Wl,-dead_strip"); // Remove dead code
            println!("cargo:rustc-link-arg=-Wl,-dead_strip_dylibs"); // Remove unused dylibs
            emit_build_note("Applied iOS/macOS build optimizations");
        }
        (_, Some("wasm32")) => {
            // WASM-specific optimizations
            println!("cargo:rustc-link-arg=--gc-sections"); // Remove unused sections
            println!("cargo:rustc-link-arg=--strip-all"); // Strip symbols
            emit_build_note("Applied WASM build optimizations");
        }
        (Some("linux"), _) => {
            // Linux-specific optimizations
            println!("cargo:rustc-link-arg=-Wl,--gc-sections");
            emit_build_note("Applied Linux build optimizations");
        }
        _ => {
            // No specific optimizations for other platforms
            emit_build_note("No specific build optimizations applied");
        }
    }
}

/// Get Git SHA of current commit
fn get_git_sha() -> Option<String> {
    use std::process::Command;

    // Try short SHA first
    if let Ok(output) = Command::new("git")
        .args(&["rev-parse", "--short", "HEAD"])
        .output()
    {
        if output.status.success() {
            if let Ok(sha) = String::from_utf8(output.stdout) {
                return Some(sha.trim().to_string());
            }
        }
    }

    // Fallback to full SHA
    if let Ok(output) = Command::new("git").args(&["rev-parse", "HEAD"]).output() {
        if output.status.success() {
            if let Ok(sha) = String::from_utf8(output.stdout) {
                let short_sha = sha.trim().chars().take(8).collect();
                return Some(short_sha);
            }
        }
    }

    None
}
