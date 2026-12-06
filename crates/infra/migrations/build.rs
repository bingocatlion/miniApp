//! Embeds every migration's SQL and optional `metadata.toml` byte-for-byte (for the migrations.lock.json hash gate,
//! which always covers both sets, whatever the `im` feature), `db/{migrations.lock.json,roles.sql,rls.sql}` and the
//! RLS exemption contract `docs/detailed-design/db/rls-exempt.json`. diesel's `embed_migrations!` embeds the same
//! directories for running (`im` only with the `im` feature).
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const WORKSPACE_ROOT: &str = "../../..";

/// Watches inputs relative to the Cargo package and returns a suffix for the current compiler's manifest path.
fn track_source(root: &Path, source: &Path) -> Result<String, std::path::StripPrefixError> {
    let relative = Path::new(WORKSPACE_ROOT).join(source.strip_prefix(root)?);
    println!("cargo:rerun-if-changed={}", relative.display());
    Ok(format!("/{}", relative.display()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR");
    let root = PathBuf::from(manifest_dir)
        .join(WORKSPACE_ROOT)
        .canonicalize()?;
    let db = root.join("db");
    track_source(&root, &db)?;
    let mut out = String::from(
        "/// Every migration file of both sets as `(\"<set>/<dir>/<file>\", bytes)`, in set and migration directory order.\npub static EMBEDDED_FILES: &[(&str, &[u8])] = &[\n",
    );
    for set in ["core", "im"] {
        let base = db.join("migrations").join(set);
        track_source(&root, &base)?;
        let mut dirs: Vec<String> = std::fs::read_dir(&base)?
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        dirs.sort();
        for d in &dirs {
            track_source(&root, &base.join(d))?;
            for f in ["up.sql", "down.sql", "metadata.toml"] {
                let p = base.join(d).join(f);
                if p.exists() {
                    let suffix = track_source(&root, &p)?;
                    writeln!(
                        out,
                        "    (\"{set}/{d}/{f}\", include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {suffix:?}))),",
                    )?;
                }
            }
        }
    }
    out.push_str("];\n");
    for (name, file) in [
        ("LOCK_JSON", db.join("migrations.lock.json")),
        ("ROLES_SQL", db.join("roles.sql")),
        ("RLS_SQL", db.join("rls.sql")),
        (
            "RLS_EXEMPT_JSON",
            root.join("docs/detailed-design/db/rls-exempt.json"),
        ),
    ] {
        let suffix = track_source(&root, &file)?;
        writeln!(
            out,
            "/// `{}`.\npub static {name}: &str = include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {suffix:?}));",
            file.strip_prefix(&root)?.display()
        )?;
    }
    std::fs::write(
        Path::new(&std::env::var("OUT_DIR")?).join("embedded.rs"),
        out,
    )?;
    Ok(())
}
