use prost::Message;
use prost_types::{DescriptorProto, FileDescriptorSet};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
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
        let reflection_path = out_dir.join("im-protocol-reflection.bin");
        generate_reflection_descriptor(&reflection_path);
        write_history_descriptor(&reflection_path, &out_dir.join("im-history-reflection.bin"));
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

const HISTORY_ROOTS: [&str; 2] = [".im.protocol.StoredMessage", ".im.protocol.MessageContent"];

/// Writes a descriptor bundle for ProtoJSON history while retaining the original file imports.
fn write_history_descriptor(reflection_path: &Path, history_path: &Path) {
    let source = fs::read(reflection_path).expect("read generated reflection descriptor");
    let mut schema =
        FileDescriptorSet::decode(source.as_slice()).expect("decode reflection descriptor");
    let retained = history_type_owners(&schema);
    for file in &mut schema.file {
        let package = file.package().to_owned();
        file.message_type
            .retain(|message| retained.contains(&qualified(&package, message.name())));
        file.enum_type
            .retain(|enumeration| retained.contains(&qualified(&package, enumeration.name())));
        file.service.clear();
    }
    fs::write(history_path, schema.encode_to_vec()).expect("write history reflection descriptor");
}

/// Follows protobuf references and retains a nested type together with its enclosing message.
fn history_type_owners(schema: &FileDescriptorSet) -> HashSet<String> {
    let mut owners = HashMap::new();
    let mut pending = HISTORY_ROOTS.to_vec();
    for file in &schema.file {
        for message in &file.message_type {
            owners.insert(qualified(file.package(), message.name()), Some(message));
        }
        for enumeration in &file.enum_type {
            owners.insert(qualified(file.package(), enumeration.name()), None);
        }
        for extension in &file.extension {
            pending.extend(
                [
                    extension.extendee.as_deref(),
                    extension.type_name.as_deref(),
                ]
                .into_iter()
                .flatten(),
            );
        }
    }

    let mut retained = HashSet::new();
    while let Some(reference) = pending.pop() {
        let (owner, message) = std::iter::successors(Some(reference), |name| {
            name.rsplit_once('.').map(|(parent, _)| parent)
        })
        .find_map(|name| owners.get_key_value(name))
        .unwrap_or_else(|| panic!("missing history descriptor reference: {reference}"));
        if retained.insert(owner.clone()) {
            if let Some(message) = message {
                append_references(message, &mut pending);
            }
        }
    }
    retained
}

/// Collects type references from the complete definition, including nested messages and map entries.
fn append_references<'a>(message: &'a DescriptorProto, pending: &mut Vec<&'a str>) {
    for field in message.field.iter().chain(&message.extension) {
        pending.extend(
            [field.type_name.as_deref(), field.extendee.as_deref()]
                .into_iter()
                .flatten(),
        );
    }
    for nested in &message.nested_type {
        append_references(nested, pending);
    }
}

/// Matches the absolute type names emitted by protoc.
fn qualified(package: &str, name: &str) -> String {
    if package.is_empty() {
        format!(".{name}")
    } else {
        format!(".{package}.{name}")
    }
}
