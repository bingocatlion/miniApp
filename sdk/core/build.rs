use std::env;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=MP_FFMPEG_ROOT");
    println!("cargo:rerun-if-env-changed=WK_FFMPEG_ROOT");
    if env::var_os("CARGO_FEATURE_FFMPEG_LINKED").is_none() {
        return;
    }

    let root = env::var("MP_FFMPEG_ROOT")
        .or_else(|_| env::var("WK_FFMPEG_ROOT"))
        .unwrap_or_else(|_| "/Volumes/KIOXIA/Mp/ffmpeg_lib".to_string());
    let root = PathBuf::from(root);
    let target = env::var("TARGET").expect("TARGET should be set by cargo");
    let lib_dir = ffmpeg_lib_dir(&root, &target)
        .unwrap_or_else(|| panic!("unsupported ffmpeg-linked target or missing libs: {target}"));
    let link_kind = ffmpeg_link_kind(&target, &lib_dir);

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in [
        "avformat",
        "avcodec",
        "avfilter",
        "swscale",
        "swresample",
        "avutil",
    ] {
        println!("cargo:rustc-link-lib={link_kind}={lib}");
    }
    if ffmpeg_library_exists(&lib_dir, link_kind, "avdevice") {
        println!("cargo:rustc-link-lib={link_kind}=avdevice");
    }
    if ffmpeg_library_exists(&lib_dir, link_kind, "x264") {
        println!("cargo:rustc-link-lib={link_kind}=x264");
    }
    if ffmpeg_library_exists(&lib_dir, link_kind, "x265") {
        println!("cargo:rustc-link-lib={link_kind}=x265");
    }
    if ffmpeg_library_exists(&lib_dir, link_kind, "vpx") {
        println!("cargo:rustc-link-lib={link_kind}=vpx");
    }

    if target.contains("apple-ios") || target.contains("apple-darwin") {
        println!("cargo:rustc-link-lib=framework=VideoToolbox");
        println!("cargo:rustc-link-lib=framework=AudioToolbox");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=CoreMedia");
        println!("cargo:rustc-link-lib=framework=CoreVideo");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-lib=z");
        println!("cargo:rustc-link-lib=bz2");
        println!("cargo:rustc-link-lib=c++");
        println!("cargo:rustc-link-lib=iconv");
    } else if target.contains("linux-android") {
        println!("cargo:rustc-link-lib=z");
        println!("cargo:rustc-link-lib=dl");
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=log");
    } else if target.contains("windows") {
        println!("cargo:rustc-link-lib=bcrypt");
        println!("cargo:rustc-link-lib=ws2_32");
    } else if target.contains("linux") {
        println!("cargo:rustc-link-lib=z");
        println!("cargo:rustc-link-lib=dl");
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=stdc++");
    }
}

fn ffmpeg_link_kind(target: &str, lib_dir: &Path) -> &'static str {
    if target.contains("apple-ios") {
        return "static";
    }
    if lib_dir.join("libavcodec.dylib").is_file()
        || lib_dir.join("libavcodec.so").is_file()
        || lib_dir.join("avcodec.lib").is_file()
    {
        "dylib"
    } else {
        "static"
    }
}

fn ffmpeg_library_exists(lib_dir: &Path, link_kind: &str, name: &str) -> bool {
    if link_kind == "static" {
        return lib_dir.join(format!("lib{name}.a")).is_file();
    }
    lib_dir.join(format!("lib{name}.so")).is_file()
        || lib_dir.join(format!("lib{name}.dylib")).is_file()
        || lib_dir.join(format!("{name}.lib")).is_file()
}

fn ffmpeg_lib_dir(root: &Path, target: &str) -> Option<PathBuf> {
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
    let has_codec = dir.join("libavcodec.a").is_file()
        || dir.join("libavcodec.so").is_file()
        || dir.join("libavcodec.dylib").is_file()
        || dir.join("avcodec.lib").is_file();
    has_codec.then_some(dir)
}
