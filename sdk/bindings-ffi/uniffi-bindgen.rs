use anyhow::{bail, Context, Result};
use camino::{Utf8Path, Utf8PathBuf};
use cargo_metadata::MetadataCommand;
use uniffi::{
    generate_bindings_library_mode, CargoMetadataConfigSupplier, KotlinBindingGenerator,
    SwiftBindingGenerator,
};
use uniffi_bindgen::{generate_bindings, guess_crate_root};

fn main() {
    if let Err(err) = run() {
        eprintln!("{err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();

    if args.len() < 2 {
        bail!("Usage: uniffi-bindgen generate (--library <path> | <file.udl> [--config <uniffi.toml>]) --language <lang> --out-dir <dir>");
    }

    if args[1] != "generate" {
        bail!("Unknown command: {}", args[1]);
    }

    let mut library_path: Option<String> = None;
    let mut languages: Vec<String> = Vec::new();
    let mut out_dir: Option<String> = None;
    let mut udl_file: Option<String> = None;
    let mut config_file: Option<String> = None;

    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--library" => {
                if i + 1 < args.len() {
                    library_path = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    bail!("--library requires a path");
                }
            }
            "--language" => {
                if i + 1 < args.len() {
                    languages.push(args[i + 1].clone());
                    i += 2;
                } else {
                    bail!("--language requires a language");
                }
            }
            "--out-dir" => {
                if i + 1 < args.len() {
                    out_dir = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    bail!("--out-dir requires a directory");
                }
            }
            "--config" => {
                if i + 1 < args.len() {
                    config_file = Some(args[i + 1].clone());
                    i += 2;
                } else {
                    bail!("--config requires a path");
                }
            }
            _ => {
                if args[i].ends_with(".udl") {
                    udl_file = Some(args[i].clone());
                }
                i += 1;
            }
        }
    }

    let out_dir = out_dir.context("--out-dir is required")?;
    if languages.is_empty() {
        bail!("--language is required");
    }

    let out_dir = Utf8PathBuf::from(out_dir);

    if let Some(udl_file) = udl_file {
        let udl_file = Utf8PathBuf::from(udl_file);
        // The feature-filtered UDL lives in OUT_DIR (build.rs), away from this crate's uniffi.toml: default the
        // config to the crate's own file so package / module names (co.mp.sdk, MpSdk) apply.
        let config_file =
            Utf8PathBuf::from(config_file.unwrap_or_else(|| {
                concat!(env!("CARGO_MANIFEST_DIR"), "/uniffi.toml").to_string()
            }));
        let staged = if guess_crate_root(&udl_file).is_err() {
            Some(stage_external_udl(&udl_file)?)
        } else {
            None
        };
        let udl = staged.as_ref().map(|(_, path)| path).unwrap_or(&udl_file);
        for language in languages {
            generate_udl_bindings(udl, &config_file, &out_dir, language.as_str())?;
        }
    } else {
        let library_path = Utf8PathBuf::from(library_path.context("--library is required")?);
        let metadata = MetadataCommand::new()
            .exec()
            .context("error running cargo metadata")?;
        let config_supplier = CargoMetadataConfigSupplier::from(metadata);
        for language in languages {
            generate_library_bindings(
                &library_path,
                &out_dir,
                &config_supplier,
                language.as_str(),
            )?;
        }
    }

    Ok(())
}

/// Gives UniFFI's UDL parser the crate layout it expects for files from Cargo OUT_DIR.
fn stage_external_udl(udl: &Utf8Path) -> Result<(tempfile::TempDir, Utf8PathBuf)> {
    let temporary = tempfile::tempdir().context("create temporary UDL crate")?;
    let root = Utf8Path::from_path(temporary.path()).context("temporary UDL path is not UTF-8")?;
    let source = root.join("src");
    std::fs::create_dir(&source)?;
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"mp-sdk-ffi\"\nversion = \"0.0.0\"\n",
    )?;
    let path = source.join(udl.file_name().context("UDL source requires a filename")?);
    std::fs::copy(udl, &path).context("stage filtered UDL for foreign bindings")?;
    Ok((temporary, path))
}

fn generate_udl_bindings(
    udl_file: &Utf8Path,
    config_file: &Utf8Path,
    out_dir: &Utf8Path,
    language: &str,
) -> Result<()> {
    match language.to_ascii_lowercase().as_str() {
        "kotlin" | "kt" | "kts" => generate_bindings(
            udl_file,
            Some(config_file),
            KotlinBindingGenerator,
            Some(out_dir),
            None,
            None,
            false,
        )?,
        "swift" => generate_bindings(
            udl_file,
            Some(config_file),
            SwiftBindingGenerator,
            Some(out_dir),
            None,
            None,
            false,
        )?,
        other => bail!("Unknown or unsupported target language: {other}"),
    };
    Ok(())
}

fn generate_library_bindings(
    library_path: &Utf8Path,
    out_dir: &Utf8Path,
    config_supplier: &CargoMetadataConfigSupplier,
    language: &str,
) -> Result<()> {
    match language.to_ascii_lowercase().as_str() {
        "kotlin" | "kt" | "kts" => {
            generate_bindings_library_mode(
                library_path,
                None,
                &KotlinBindingGenerator,
                config_supplier,
                None,
                out_dir,
                false,
            )?;
        }
        "swift" => {
            generate_bindings_library_mode(
                library_path,
                None,
                &SwiftBindingGenerator,
                config_supplier,
                None,
                out_dir,
                false,
            )?;
        }
        other => bail!("Unknown or unsupported target language: {other}"),
    }
    Ok(())
}
