/// Compiles the legacy protobuf schema and the message envelope v2 RPC types.
///
/// `protoc` resolution: an explicit `PROTOC` environment variable wins; otherwise the vendored
/// binary from `protoc-bin-vendored` is used so builds do not depend on a host-installed protoc
/// (migration S2: hermetic local/CI builds).
fn main() {
    println!("cargo:rerun-if-env-changed=PROTOC");
    println!("cargo:rerun-if-changed=proto");
    if std::env::var_os("PROTOC").is_none() {
        let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc binary");
        // Build scripts are single-threaded; the variable is only read by prost-build below.
        std::env::set_var("PROTOC", protoc);
    }
    let out_dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    prost_build::Config::new()
        .file_descriptor_set_path(out_dir.join("im-protocol-descriptor.bin"))
        .compile_protos(
            &["proto/base.proto", "proto/message_envelope.proto"],
            &["proto/"],
        )
        .expect("Failed to compile protobuf files");
}
