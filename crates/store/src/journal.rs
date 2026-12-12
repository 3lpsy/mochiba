use sea_orm::sqlx::sqlite::SqliteJournalMode;

/// The journal of a `SQLite` database file. WAL lets reads proceed during a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SqliteJournal {
    #[default]
    Rollback,
    Wal,
}

impl SqliteJournal {
    pub(crate) const fn mode(self) -> SqliteJournalMode {
        match self {
            Self::Rollback => SqliteJournalMode::Delete,
            Self::Wal => SqliteJournalMode::Wal,
        }
    }

    /// Readers share a WAL file. Each connection to an in-memory database is its own database.
    pub(crate) fn connections(self, url: &str) -> u32 {
        let is_memory = url.contains(":memory:") || url.contains("mode=memory");
        match self {
            Self::Wal if !is_memory => 4,
            _ => 1,
        }
    }
}
