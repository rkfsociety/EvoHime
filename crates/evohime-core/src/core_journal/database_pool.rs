use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
};

use evohime_local_storage::{LocalDatabase, StorageError};

use super::EVENT_JOURNAL_DATABASE_POOL_SIZE;

struct PoolState {
    idle: Vec<LocalDatabase>,
    total: usize,
    generation: u64,
    maintenance: bool,
}

/// A small blocking pool for independent EventJournal read and RAG operations.
///
/// Migration is completed before this pool is constructed. Connections are
/// opened lazily up to a fixed bound and returned to the pool after each
/// operation, so a search never invokes the schema installers.
pub(crate) struct PreparedDatabasePool {
    path: PathBuf,
    max_size: usize,
    state: Mutex<PoolState>,
    available: Condvar,
}

pub(crate) struct PreparedDatabaseLease {
    pool: Arc<PreparedDatabasePool>,
    database: Option<LocalDatabase>,
    generation: u64,
}

pub(crate) struct PreparedDatabaseMaintenance {
    pool: Arc<PreparedDatabasePool>,
}

impl PreparedDatabasePool {
    pub(crate) fn new(path: impl AsRef<Path>) -> Result<Arc<Self>, StorageError> {
        let path = path.as_ref().to_path_buf();
        let database = LocalDatabase::open_prepared(&path)?;
        Ok(Arc::new(Self {
            path,
            max_size: EVENT_JOURNAL_DATABASE_POOL_SIZE,
            state: Mutex::new(PoolState {
                idle: vec![database],
                total: 1,
                generation: 0,
                maintenance: false,
            }),
            available: Condvar::new(),
        }))
    }

    pub(crate) fn checkout(self: &Arc<Self>) -> Result<PreparedDatabaseLease, StorageError> {
        loop {
            let mut state = self.state.lock().map_err(|_| {
                StorageError::InvalidInput("prepared database pool is poisoned".into())
            })?;
            if state.maintenance {
                state = self.available.wait(state).map_err(|_| {
                    StorageError::InvalidInput("prepared database pool is poisoned".into())
                })?;
                drop(state);
                continue;
            }
            if let Some(database) = state.idle.pop() {
                return Ok(PreparedDatabaseLease {
                    pool: Arc::clone(self),
                    database: Some(database),
                    generation: state.generation,
                });
            }
            if state.total < self.max_size {
                state.total += 1;
                let generation = state.generation;
                drop(state);
                match LocalDatabase::open_prepared(&self.path) {
                    Ok(database) => {
                        let mut state = self.state.lock().map_err(|_| {
                            StorageError::InvalidInput("prepared database pool is poisoned".into())
                        })?;
                        if state.generation != generation {
                            state.total = state.total.saturating_sub(1);
                            self.available.notify_all();
                            continue;
                        }
                        return Ok(PreparedDatabaseLease {
                            pool: Arc::clone(self),
                            database: Some(database),
                            generation,
                        });
                    }
                    Err(error) => {
                        let mut state = self.state.lock().map_err(|_| {
                            StorageError::InvalidInput("prepared database pool is poisoned".into())
                        })?;
                        state.total = state.total.saturating_sub(1);
                        self.available.notify_one();
                        return Err(error);
                    }
                }
            }
            state = self.available.wait(state).map_err(|_| {
                StorageError::InvalidInput("prepared database pool is poisoned".into())
            })?;
            drop(state);
        }
    }

    /// Closes idle connections and blocks new checkouts while Core owns the primary database.
    pub(crate) fn try_begin_maintenance(self: &Arc<Self>) -> Option<PreparedDatabaseMaintenance> {
        let mut state = self.state.lock().ok()?;
        if state.maintenance || state.total != state.idle.len() {
            return None;
        }
        state.maintenance = true;
        state.total = 0;
        state.idle.clear();
        Some(PreparedDatabaseMaintenance {
            pool: Arc::clone(self),
        })
    }

    /// Drops idle connections and fences in-flight connections from being
    /// returned after a database restore replaces the SQLite file.
    pub(crate) fn invalidate(&self) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        state.generation = state.generation.wrapping_add(1);
        state.total = state.total.saturating_sub(state.idle.len());
        state.idle.clear();
        self.available.notify_all();
    }

    #[cfg(test)]
    fn idle_len(&self) -> usize {
        self.state.lock().expect("pool state").idle.len()
    }
}

impl Drop for PreparedDatabaseMaintenance {
    fn drop(&mut self) {
        let Ok(mut state) = self.pool.state.lock() else {
            return;
        };
        state.maintenance = false;
        self.pool.available.notify_all();
    }
}

impl PreparedDatabaseLease {
    pub(crate) fn database(&self) -> Option<&LocalDatabase> {
        self.database.as_ref()
    }

    pub(crate) fn database_mut(&mut self) -> Option<&mut LocalDatabase> {
        self.database.as_mut()
    }
}

impl Drop for PreparedDatabaseLease {
    fn drop(&mut self) {
        let Some(database) = self.database.take() else {
            return;
        };
        let Ok(mut state) = self.pool.state.lock() else {
            return;
        };
        if self.generation == state.generation {
            state.idle.push(database);
        } else {
            state.total = state.total.saturating_sub(1);
        }
        self.pool.available.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn database_path() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().expect("unique temporary directory");
        let path = directory.path().join("prepared-pool.db");
        (directory, path)
    }

    #[test]
    fn reuses_connections_and_stays_bounded() {
        let (_directory, path) = database_path();
        let _ = fs::remove_file(&path);
        let _database = LocalDatabase::open(&path).expect("database opens");
        let pool = PreparedDatabasePool::new(&path).expect("pool opens");
        assert_eq!(pool.idle_len(), 1);

        let first = pool.checkout().expect("first checkout");
        assert_eq!(pool.idle_len(), 0);
        drop(first);
        assert_eq!(pool.idle_len(), 1);

        let mut leases = Vec::new();
        for _ in 0..EVENT_JOURNAL_DATABASE_POOL_SIZE {
            leases.push(pool.checkout().expect("bounded checkout"));
        }
        assert_eq!(pool.idle_len(), 0);
        drop(leases);
        assert_eq!(pool.idle_len(), EVENT_JOURNAL_DATABASE_POOL_SIZE);

        let stale = pool.checkout().expect("stale checkout");
        pool.invalidate();
        drop(stale);
        assert_eq!(pool.idle_len(), 0);
        let fresh = pool.checkout().expect("fresh checkout");
        drop(fresh);
        assert_eq!(pool.idle_len(), 1);

        drop(pool);
        drop(_database);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("db-wal"));
        let _ = fs::remove_file(path.with_extension("db-shm"));
    }

    #[tokio::test]
    async fn journal_replay_uses_a_pooled_connection_while_primary_connection_is_locked() {
        let (_directory, path) = database_path();
        let _ = fs::remove_file(&path);
        let journal = crate::EventJournal::open(&path).expect("journal opens");
        {
            let database = journal.database.lock().await;
            database
                .append_event("task-1", "task.started", b"{}")
                .expect("event appends");
        }

        let primary = journal.database.lock().await;
        let replay = tokio::time::timeout(std::time::Duration::from_secs(1), journal.replay(0, 10))
            .await
            .expect("pooled read does not wait for the primary mutex")
            .expect("replay succeeds");
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].event_type, "task.started");
        drop(primary);

        drop(journal);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("db-wal"));
        let _ = fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn maintenance_gate_waits_for_leases_and_blocks_new_checkouts() {
        let (_directory, path) = database_path();
        let _database = LocalDatabase::open(&path).expect("database opens");
        let pool = PreparedDatabasePool::new(&path).expect("pool opens");

        let active = pool.checkout().expect("lease acquired");
        assert!(pool.try_begin_maintenance().is_none());
        drop(active);

        let maintenance = pool
            .try_begin_maintenance()
            .expect("idle pool enters maintenance");
        let pool_for_reader = Arc::clone(&pool);
        let (started_sender, started_receiver) = std::sync::mpsc::sync_channel(1);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            started_sender.send(()).expect("reader thread started");
            let _lease = pool_for_reader.checkout().expect("lease after maintenance");
            sender.send(()).expect("maintenance released");
        });
        started_receiver
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("reader thread reached the pool");
        assert!(receiver
            .recv_timeout(std::time::Duration::from_millis(20))
            .is_err());
        drop(maintenance);
        receiver
            .recv_timeout(std::time::Duration::from_secs(1))
            .expect("checkout resumes after maintenance");
        reader.join().expect("reader thread completes");
    }
}
