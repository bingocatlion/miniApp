/// Compiles the three-layer protobuf schema (base.proto imports api.proto and types.proto).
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
    prost_build::compile_protos(&["proto/base.proto"], &["proto/"])
        .expect("Failed to compile protobuf files");
}
