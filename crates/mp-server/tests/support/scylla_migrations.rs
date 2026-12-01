//! Versioned migration fixtures shared by real ScyllaDB contract tests.

use std::fs;
use std::path::{Path, PathBuf};

/// Collect migration statements from both crates and preserve the version order.
pub fn versioned_cql() -> Vec<(PathBuf, Vec<String>)> {
    let host = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = ["scylla/migrations", "../mp-im/scylla/migrations"]
        .into_iter()
        .flat_map(|root| {
            fs::read_dir(host.join(root))
                .unwrap_or_else(|error| panic!("read {root}: {error}"))
                .map(|entry| entry.unwrap().path().join("up.scylla.cql"))
                .filter(|file| file.is_file())
        })
        .collect::<Vec<_>>();
    files.sort_by(|left, right| {
        left.parent()
            .and_then(Path::file_name)
            .cmp(&right.parent().and_then(Path::file_name))
    });
    files
        .into_iter()
        .map(|file| {
            let source = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("read {}: {error}", file.display()));
            let body = source
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n");
            let statements = body
                .split(';')
                .map(str::trim)
                .filter(|sql| !sql.is_empty())
                .map(str::to_owned)
                .collect();
            (file, statements)
        })
        .collect()
}
