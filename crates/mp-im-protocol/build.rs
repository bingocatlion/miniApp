use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

const PROTO_FILES: [&str; 2] = ["proto/base.proto", "proto/message_envelope.proto"];
const PROTO_INCLUDE: &str = "proto/";

/// Compiles the legacy protobuf schema and the message envelope v2 RPC types.
///
/// `protoc` resolution: an explicit `PROTOC` environment variable wins; otherwise the vendored
/// binary from `protoc-bin-vendored` is used so builds do not depend on a host-installed protoc
/// (migration S2: hermetic local/CI builds).
fn main() {
    println!("cargo:rerun-if-env-changed=PROTOC");
    println!("cargo:rerun-if-env-changed=PROTOC_INCLUDE");
    println!("cargo:rerun-if-changed=proto");
    if env::var_os("PROTOC").is_none() {
        let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc binary");
        // The build script is single-threaded and both generators use the same compiler.
        env::set_var("PROTOC", protoc);
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    prost_build::Config::new()
        .file_descriptor_set_path(out_dir.join("im-protocol-descriptor.bin"))
        .compile_protos(&PROTO_FILES, &[PROTO_INCLUDE])
        .expect("Failed to compile protobuf files");
    if env::var_os("CARGO_FEATURE_DESCRIPTOR_SET").is_some() {
        generate_reflection_descriptor(&out_dir.join("im-protocol-reflection.bin"));
    }
}

/// Writes the same schema and imports without the source information used by code generation.
fn generate_reflection_descriptor(path: &Path) {
    let mut command = Command::new(prost_build::protoc_from_env());
    command
        .arg("--include_imports")
        .arg("-o")
        .arg(path)
        .arg("-I")
        .arg(PROTO_INCLUDE);
    if let Some(include) = prost_build::protoc_include_from_env() {
        command.arg("-I").arg(include);
    }
    let output = command
        .args(PROTO_FILES)
        .output()
        .expect("Failed to run protoc for the reflection descriptors");
    assert!(
        output.status.success(),
        "Failed to generate reflection descriptors: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
