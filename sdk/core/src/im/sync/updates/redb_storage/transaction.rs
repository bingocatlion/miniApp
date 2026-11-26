//! Routes access through a standalone transaction or the current synchronous batch.

use redb::{
    AccessGuard, CommitError, Database, Range, ReadOnlyTable, ReadTransaction, ReadableTable,
    RedbKey, RedbValue, StorageError, Table, TableDefinition, TableError, TransactionError,
    WriteTransaction,
};
use send_wrapper::SendWrapper;
use std::borrow::Borrow;
use std::ops::RangeBounds;

/// A database handle, optionally bound to a write transaction on the calling thread.
pub(super) struct DatabaseAccess<'store, 'db: 'store> {
    pub database: &'store Database,
    pub batch: Option<&'store SendWrapper<WriteTransaction<'db>>>,
}

impl<'store, 'db: 'store> DatabaseAccess<'store, 'db> {
    /// Reads the committed snapshot or the batch's own uncommitted writes.
    pub fn begin_read(&self) -> Result<ReadAccess<'store, 'db>, TransactionError> {
        match self.batch {
            Some(batch) => on_batch_thread(batch).map(ReadAccess::Batch),
            None => self.database.begin_read().map(ReadAccess::Snapshot),
        }
    }

    /// Opens a standalone write transaction or borrows the transaction owned by the batch.
    pub fn begin_write(&self) -> Result<WriteAccess<'store, 'db>, TransactionError> {
        match self.batch {
            Some(batch) => on_batch_thread(batch).map(WriteAccess::Batch),
            None => self
                .database
                .begin_write()
                .map(Box::new)
                .map(WriteAccess::Standalone),
        }
    }
}

/// Checks thread affinity before accessing the non-Send redb transaction.
fn on_batch_thread<'store, 'db>(
    batch: &'store SendWrapper<WriteTransaction<'db>>,
) -> Result<&'store WriteTransaction<'db>, TransactionError> {
    if !batch.valid() {
        return Err(TransactionError::Storage(StorageError::Io(
            std::io::Error::other("redb updates batch accessed on another thread"),
        )));
    }
    Ok(batch)
}

/// Read context that owns a snapshot or borrows the current writer.
pub(super) enum ReadAccess<'store, 'db: 'store> {
    Snapshot(ReadTransaction<'store>),
    Batch(&'store WriteTransaction<'db>),
}

impl<'db> ReadAccess<'_, 'db> {
    /// Opens the same logical table in either read context.
    pub fn open_table<K: RedbKey + 'static, V: RedbValue + 'static>(
        &self,
        table: TableDefinition<'_, K, V>,
    ) -> Result<ReadTable<'_, 'db, K, V>, TableError> {
        match self {
            Self::Snapshot(tx) => tx.open_table(table).map(ReadTable::Snapshot),
            Self::Batch(tx) => tx.open_table(table).map(ReadTable::Batch),
        }
    }
}

/// Table read operations shared by committed snapshots and batch reads.
pub(super) enum ReadTable<'table, 'db: 'table, K: RedbKey + 'static, V: RedbValue + 'static> {
    Snapshot(ReadOnlyTable<'table, K, V>),
    Batch(Table<'db, 'table, K, V>),
}

impl<K: RedbKey + 'static, V: RedbValue + 'static> ReadTable<'_, '_, K, V> {
    /// Reads a key within this table's snapshot.
    pub fn get<'key>(
        &self,
        key: impl Borrow<K::SelfType<'key>>,
    ) -> Result<Option<AccessGuard<'_, V>>, StorageError> {
        match self {
            Self::Snapshot(table) => table.get(key),
            Self::Batch(table) => table.get(key),
        }
    }

    /// Iterates entries within this table's snapshot.
    pub fn iter(&self) -> Result<Range<'_, K, V>, StorageError> {
        match self {
            Self::Snapshot(table) => table.iter(),
            Self::Batch(table) => table.iter(),
        }
    }

    /// Iterates an ordered key interval in the committed or current batch view.
    pub fn range<'key, Bound>(
        &self,
        range: impl RangeBounds<Bound> + 'key,
    ) -> Result<Range<'_, K, V>, StorageError>
    where
        Bound: Borrow<K::SelfType<'key>> + 'key,
    {
        match self {
            Self::Snapshot(table) => table.range(range),
            Self::Batch(table) => table.range(range),
        }
    }
}

/// Write context that commits itself or defers its commit to the owning batch.
pub(super) enum WriteAccess<'store, 'db: 'store> {
    Standalone(Box<WriteTransaction<'store>>),
    Batch(&'store WriteTransaction<'db>),
}

impl<'store, 'db: 'store> WriteAccess<'store, 'db> {
    /// Opens a mutable table against the active writer.
    pub fn open_table<K: RedbKey + 'static, V: RedbValue + 'static>(
        &self,
        table: TableDefinition<'_, K, V>,
    ) -> Result<WriteTable<'_, 'store, 'db, K, V>, TableError> {
        match self {
            Self::Standalone(tx) => tx.open_table(table).map(WriteTable::Standalone),
            Self::Batch(tx) => tx.open_table(table).map(WriteTable::Batch),
        }
    }

    /// Commits standalone writes. The batch owner commits borrowed writes after all operations succeed.
    pub fn commit(self) -> Result<(), CommitError> {
        match self {
            Self::Standalone(tx) => tx.commit(),
            Self::Batch(_) => Ok(()),
        }
    }
}

/// Mutable table backed by either writer lifetime.
pub(super) enum WriteTable<
    'table,
    'store: 'table,
    'db: 'store,
    K: RedbKey + 'static,
    V: RedbValue + 'static,
> {
    Standalone(Table<'store, 'table, K, V>),
    Batch(Table<'db, 'table, K, V>),
}

impl<K: RedbKey + 'static, V: RedbValue + 'static> WriteTable<'_, '_, '_, K, V> {
    /// Reads the value visible to the active writer.
    pub fn get<'key>(
        &self,
        key: impl Borrow<K::SelfType<'key>>,
    ) -> Result<Option<AccessGuard<'_, V>>, StorageError> {
        match self {
            Self::Standalone(table) => table.get(key),
            Self::Batch(table) => table.get(key),
        }
    }

    /// Iterates entries visible to the active writer.
    pub fn iter(&self) -> Result<Range<'_, K, V>, StorageError> {
        match self {
            Self::Standalone(table) => table.iter(),
            Self::Batch(table) => table.iter(),
        }
    }

    /// Inserts a value into the active writer.
    pub fn insert<'key>(
        &mut self,
        key: impl Borrow<K::SelfType<'key>>,
        value: impl Borrow<V::SelfType<'key>>,
    ) -> Result<Option<AccessGuard<'_, V>>, StorageError> {
        match self {
            Self::Standalone(table) => table.insert(key, value),
            Self::Batch(table) => table.insert(key, value),
        }
    }

    /// Removes a key from the active writer.
    pub fn remove<'key>(
        &mut self,
        key: impl Borrow<K::SelfType<'key>>,
    ) -> Result<Option<AccessGuard<'_, V>>, StorageError> {
        match self {
            Self::Standalone(table) => table.remove(key),
            Self::Batch(table) => table.remove(key),
        }
    }
}
