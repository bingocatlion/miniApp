//! Coalesces durable work and reads current PostgreSQL projections in bounded batches.

use std::collections::{btree_map::Entry, BTreeMap};

use diesel::pg::PgConnection;
use uuid::Uuid;

use crate::repository::RepositoryError;
use crate::search::{
    document::{DocBuilder, DocumentChange},
    error::SearchResult,
    projection::{self, ProjectionKey},
    queue::{PendingProjection, RowDisposition},
};
use crate::search_index::IndexKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    kind: IndexKind,
    tenant: Uuid,
    id: Uuid,
}

#[derive(Clone, Copy)]
struct Intent {
    row: usize,
    generation: i64,
    delete: bool,
}

pub(super) struct Work {
    pub row: usize,
    pub id: Uuid,
    pub generation: i64,
    pub change: SearchResult<DocumentChange>,
}

pub(super) struct Plan {
    pub dispositions: Vec<RowDisposition>,
    pub groups: BTreeMap<(IndexKind, Uuid), Vec<Work>>,
}

/// Chooses the highest generation and lets a delete win an equal-generation tie.
fn coalesce(
    rows: &[PendingProjection],
    dispositions: &mut [RowDisposition],
) -> BTreeMap<Key, Intent> {
    let mut winners = BTreeMap::new();
    for (row, pending) in rows.iter().enumerate() {
        let kind = match pending.index.as_str() {
            "miniapps" => IndexKind::MiniApps,
            "versions" => IndexKind::Versions,
            "orgs" => IndexKind::Orgs,
            _ => continue,
        };
        let Ok(id) = Uuid::parse_str(&pending.doc_id) else {
            continue;
        };
        let delete = match pending.op.as_str() {
            "delete" => true,
            "upsert" => false,
            _ => continue,
        };
        if pending.generation < 0 {
            continue;
        }
        let key = Key {
            kind,
            tenant: pending.tenant_id,
            id,
        };
        let intent = Intent {
            row,
            generation: pending.generation,
            delete,
        };
        match winners.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(intent);
            }
            Entry::Occupied(mut slot) => {
                let old = slot.get();
                if (intent.generation, intent.delete) > (old.generation, old.delete) {
                    dispositions[old.row] = RowDisposition::Applied;
                    slot.insert(intent);
                } else {
                    dispositions[row] = RowDisposition::Applied;
                }
            }
        }
    }
    winners
}

/// Reads each kind once per tick and translates missing rows into deletes.
pub(super) fn build(
    conn: &mut PgConnection,
    rows: &[PendingProjection],
    locales: &[String],
) -> Result<Plan, RepositoryError> {
    let mut dispositions = vec![RowDisposition::Retry; rows.len()];
    let winners = coalesce(rows, &mut dispositions);
    let mut projected = BTreeMap::new();
    let miniapps = upserts(&winners, IndexKind::MiniApps);
    if !miniapps.is_empty() {
        for source in projection::miniapps(conn, &miniapps)? {
            let key = Key {
                kind: IndexKind::MiniApps,
                tenant: source.row.tenant_id,
                id: source.row.id,
            };
            let intent = winners[&key];
            projected.insert(
                key,
                DocBuilder::miniapp(source.row, &source.translations, locales, intent.generation),
            );
        }
    }
    let versions = upserts(&winners, IndexKind::Versions);
    if !versions.is_empty() {
        for source in projection::versions(conn, &versions)? {
            let key = Key {
                kind: IndexKind::Versions,
                tenant: source.tenant_id,
                id: source.id,
            };
            projected.insert(key, DocBuilder::version(source, winners[&key].generation));
        }
    }
    let orgs = upserts(&winners, IndexKind::Orgs);
    if !orgs.is_empty() {
        for source in projection::orgs(conn, &orgs)? {
            let key = Key {
                kind: IndexKind::Orgs,
                tenant: source.tenant_id,
                id: source.id,
            };
            projected.insert(key, DocBuilder::org(source, winners[&key].generation));
        }
    }
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (key, intent) in winners {
        let change = projected
            .remove(&key)
            .unwrap_or(Ok(DocumentChange::Delete { id: key.id }));
        groups
            .entry((key.kind, key.tenant))
            .or_default()
            .push(Work {
                row: intent.row,
                id: key.id,
                generation: intent.generation,
                change,
            });
    }
    tracing::debug!(
        selected = rows.len(),
        scopes = groups.len(),
        "planned search projection batch"
    );
    Ok(Plan {
        dispositions,
        groups,
    })
}

/// Extracts tenant-scoped source keys for the selected upsert winners.
fn upserts(winners: &BTreeMap<Key, Intent>, kind: IndexKind) -> Vec<ProjectionKey> {
    winners
        .iter()
        .filter(|(key, intent)| key.kind == kind && !intent.delete)
        .map(|(key, _)| ProjectionKey {
            tenant_id: key.tenant,
            doc_id: key.id,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distinct tenants never coalesce, and delete wins both generation orders shown here.
    #[test]
    fn creates_one_delete_intent_per_document() {
        let id = Uuid::from_u128(1);
        let tenant = Uuid::from_u128(2);
        let other = Uuid::from_u128(3);
        let rows: Vec<_> = [
            (tenant, 5, "upsert"),
            (tenant, 7, "delete"),
            (tenant, 6, "upsert"),
            (tenant, 7, "upsert"),
            (other, 8, "upsert"),
        ]
        .into_iter()
        .enumerate()
        .map(|(row, (tenant_id, generation, op))| PendingProjection {
            id: row as i64,
            tenant_id,
            generation,
            op: op.into(),
            index: "orgs".into(),
            doc_id: id.to_string(),
        })
        .collect();
        let mut dispositions = vec![RowDisposition::Retry; rows.len()];
        let winners = coalesce(&rows, &mut dispositions);
        assert_eq!(winners.len(), 2);
        let removed = winners[&Key {
            kind: IndexKind::Orgs,
            tenant,
            id,
        }];
        assert!(removed.delete);
        assert_eq!((removed.row, removed.generation), (1, 7));
        assert!(matches!(dispositions[0], RowDisposition::Applied));
        assert!(matches!(dispositions[2], RowDisposition::Applied));
        assert!(matches!(dispositions[3], RowDisposition::Applied));
        assert!(
            !winners[&Key {
                kind: IndexKind::Orgs,
                tenant: other,
                id
            }]
                .delete
        );
    }
}
