//! Embeds every `db/migrations/{core,im}/<dir>/{up,down}.sql` byte-for-byte (for the migrations.lock.json hash gate,
//! which always covers both sets, whatever the `im` feature), `db/{migrations.lock.json,roles.sql,rls.sql}` and the
//! RLS exemption contract `docs/detailed-design/db/rls-exempt.json`. diesel's `embed_migrations!` embeds the same
//! directories for running (`im` only with the `im` feature).
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest_dir =
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo sets CARGO_MANIFEST_DIR");
    let root = PathBuf::from(manifest_dir)
        .join("../../..")
        .canonicalize()?;
    let db = root.join("db");
    println!("cargo:rerun-if-changed={}", db.display());
    let mut out = String::from(
        "/// Every migration file of both sets as `(\"<set>/<dir>/<file>\", bytes)`, sorted.\npub static EMBEDDED_FILES: &[(&str, &[u8])] = &[\n",
    );
    for set in ["core", "im"] {
        let base = db.join("migrations").join(set);
        println!("cargo:rerun-if-changed={}", base.display());
        let mut dirs: Vec<String> = std::fs::read_dir(&base)?
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        dirs.sort();
        for d in &dirs {
            println!("cargo:rerun-if-changed={}", base.join(d).display());
            for f in ["up.sql", "down.sql"] {
                let p = base.join(d).join(f);
                if p.exists() {
                    println!("cargo:rerun-if-changed={}", p.display());
                    writeln!(
                        out,
                        "    (\"{set}/{d}/{f}\", include_bytes!({:?})),",
                        p.display().to_string()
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
        println!("cargo:rerun-if-changed={}", file.display());
        writeln!(
            out,
            "/// `{}`.\npub static {name}: &str = include_str!({:?});",
            file.strip_prefix(&root)?.display(),
            file.display().to_string()
        )?;
    }
    std::fs::write(
        Path::new(&std::env::var("OUT_DIR")?).join("embedded.rs"),
        out,
    )?;
    Ok(())
}
