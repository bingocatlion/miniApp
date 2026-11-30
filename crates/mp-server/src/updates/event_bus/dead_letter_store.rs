//! Platform dead-letter storage selection.

use std::sync::{Arc, OnceLock};

#[cfg(feature = "diesel-backend")]
pub use mp_im::updates::event_bus::dead_letter_postgres::new_sql_store;
pub use mp_im::updates::event_bus::dead_letter_store::{
    now_unix_ts, DeadLetterRecord, DeadLetterStatus, DeadLetterStore, InMemoryDeadLetterStore,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterStoreBackend {
    Memory,
    Sql,
}

impl DeadLetterStoreBackend {
    pub fn from_env() -> Self {
        match std::env::var("EVENT_BUS_DLQ_BACKEND")
            .ok()
            .map(|v| v.to_lowercase())
            .as_deref()
        {
            Some("sql") | Some("database") | Some("db") => Self::Sql,
            _ => Self::Memory,
        }
    }
}

fn dlq_max_records_from_env() -> usize {
    std::env::var("EVENT_BUS_DLQ_MAX_RECORDS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(2000)
}

fn build_default_store() -> Arc<dyn DeadLetterStore> {
    let backend = DeadLetterStoreBackend::from_env();
    match backend {
        DeadLetterStoreBackend::Memory => {
            Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
        }
        DeadLetterStoreBackend::Sql => {
            #[cfg(feature = "diesel-backend")]
            {
                match crate::db::establish_connection_pool() {
                    Ok(pool) => match new_sql_store(pool) {
                        Ok(store) => {
                            log::info!("DLQ store initialized with SQL backend");
                            store
                        }
                        Err(e) => {
                            log::warn!("DLQ SQL store init failed, fallback to memory: {}", e);
                            Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
                        }
                    },
                    Err(e) => {
                        log::warn!("DLQ SQL pool init failed, fallback to memory: {}", e);
                        Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
                    }
                }
            }
            #[cfg(not(feature = "diesel-backend"))]
            {
                log::warn!("EVENT_BUS_DLQ_BACKEND=sql ignored: no SQL feature enabled");
                Arc::new(InMemoryDeadLetterStore::new(dlq_max_records_from_env()))
            }
        }
    }
}

static GLOBAL_DLQ_STORE: OnceLock<Arc<dyn DeadLetterStore>> = OnceLock::new();

pub fn global_dead_letter_store() -> Arc<dyn DeadLetterStore> {
    Arc::clone(GLOBAL_DLQ_STORE.get_or_init(build_default_store))
}
