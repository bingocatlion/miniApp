# SDK WASM 源码快照

`WEB-IM-SOURCES.tar.gz` now includes the Rust source and build inputs used by the frozen Web SDK. The archive contains the `sdk/core` and `sdk/bindings-wasm` crates, their local protocol and kernel crates, SDK third-party path crates, root Cargo manifests, and the Rust toolchain declaration.

The emitted WASM is the frozen artifact whose SHA-256 is recorded in `third_party/sdk-wasm/RUST_LICENSES.json`. The current Web package reuses that artifact and does not compile WASM during a frontend build.

The archive records source paths and manifests from the checked-out repository revision. Rebuilding the Rust artifact requires the repository's complete workspace and the declared Rust toolchain. Use the package's `SHA256SUMS` to verify the archive before extracting it.
