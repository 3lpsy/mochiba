use std::time::Duration;

use futures_util::TryStreamExt;
use gatehouse_migrations::Migrator;
use gatehouse_orm::document;
use gatehouse_trace_context::{DatabaseSystem, Operation, database_query, operation_result};
use sea_orm::{
    ColumnTrait, ConnectOptions, Database, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect,
};
use sea_orm_migration::MigratorTrait;

use crate::validation::{MAX_BATCH_BYTES, MAX_LIST_LIMIT, ensure_key, ensure_kind, ensure_value};
use crate::{DatabaseFailure, Document, Page, SqliteJournal, StoreError};

#[derive(Clone)]
pub struct Store {
    pub(crate) database: DatabaseConnection,
}

impl Store {
    /// `SQLite` on its rollback journal, or `PostgreSQL`. Migrates before returning.
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        Self::connect_with(url, SqliteJournal::Rollback).await
    }

    /// The journal mode lives in a `SQLite` file, so every open sets it. `PostgreSQL` ignores it.
    pub async fn connect_with(url: &str, journal: SqliteJournal) -> Result<Self, StoreError> {
        let is_sqlite = url.starts_with("sqlite:");
        if url.is_empty()
            || url.len() > 8192
            || url.contains('\0')
            || !(is_sqlite || url.starts_with("postgres://") || url.starts_with("postgresql://"))
        {
            return Err(StoreError::Invalid(
                "database URL must select PostgreSQL or SQLite",
            ));
        }
        let mut options = ConnectOptions::new(url);
        options
            .max_connections(if is_sqlite {
                journal.connections(url)
            } else {
                10
            })
            .min_connections(1)
            .connect_timeout(Duration::from_secs(5))
            .acquire_timeout(Duration::from_secs(5))
            .sqlx_logging(false)
            .map_sqlx_sqlite_opts(move |options| {
                options
                    .create_if_missing(true)
                    .journal_mode(journal.mode())
                    .busy_timeout(Duration::from_secs(2))
            });
        let mut database = Database::connect(options)
            .await
            .map_err(|error| StoreError::Connect(DatabaseFailure::new(&error, url)))?;
        // Timing only: a statement may hold prompts or credentials, so neither leaves here.
        let system = if is_sqlite {
            DatabaseSystem::Sqlite
        } else {
            DatabaseSystem::Postgresql
        };
        database.set_metric_callback(move |info| database_query(system, info.elapsed));
        operation_result(Operation::StartupMigrations, Migrator::up(&database, None))
            .await
            .map_err(|error| StoreError::Migration(DatabaseFailure::new(&error, url)))?;
        Ok(Self { database })
    }

    /// One round trip on a pooled connection, bounded by the pool's acquire timeout.
    pub async fn ping(&self) -> Result<(), StoreError> {
        self.database.ping().await.map_err(|_| StoreError::Database)
    }

    pub async fn get(&self, kind: &str, id: &str) -> Result<Option<Document>, StoreError> {
        ensure_key(kind, id)?;
        document::Entity::find_by_id((kind.to_owned(), id.to_owned()))
            .filter(document::Column::IsDeleted.eq(false))
            .one(&self.database)
            .await
            .map_err(|_| StoreError::Database)?
            .map(convert)
            .transpose()
    }

    /// Return all matching documents within the limit, or reject a truncated result.
    pub async fn list(&self, kind: &str, limit: u64) -> Result<Vec<Document>, StoreError> {
        let page = self.list_page(kind, None, limit).await?;
        if page.next.is_some() {
            return Err(StoreError::Invalid(
                "list exceeds the limit; use pagination",
            ));
        }
        Ok(page.documents)
    }

    /// Cursor pages reflect current database state, not a snapshot across calls.
    pub async fn list_page(
        &self,
        kind: &str,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Page, StoreError> {
        self.list_prefix(kind, "", after, limit).await
    }

    pub async fn list_prefix(
        &self,
        kind: &str,
        prefix: &str,
        after: Option<&str>,
        limit: u64,
    ) -> Result<Page, StoreError> {
        self.list_ordered(kind, prefix, after, limit, false).await
    }

    /// Reads the newest sortable identifiers first with the same owner prefix and byte bounds.
    pub async fn list_prefix_before(
        &self,
        kind: &str,
        prefix: &str,
        before: Option<&str>,
        limit: u64,
    ) -> Result<Page, StoreError> {
        self.list_ordered(kind, prefix, before, limit, true).await
    }

    async fn list_ordered(
        &self,
        kind: &str,
        prefix: &str,
        after: Option<&str>,
        limit: u64,
        descending: bool,
    ) -> Result<Page, StoreError> {
        ensure_kind(kind)?;
        if !prefix.is_empty() {
            ensure_key(kind, prefix)?;
        }
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(StoreError::Invalid("list limit must be between 1 and 1000"));
        }
        let mut query = document::Entity::find()
            .filter(document::Column::Kind.eq(kind))
            .filter(document::Column::IsDeleted.eq(false))
            .order_by(
                document::Column::Id,
                if descending {
                    sea_orm::Order::Desc
                } else {
                    sea_orm::Order::Asc
                },
            )
            .limit(limit + 1);
        if !prefix.is_empty() {
            use sea_orm::sea_query::{Alias, Expr, Func, LikeExpr};
            let pattern = format!("{}%", prefix.replace('_', "\\_"));
            query = query.filter(document::Column::Id.like(LikeExpr::new(pattern).escape('\\')));
            // SQLite LIKE folds ASCII case; a substring equality keeps prefix identity exact.
            let length = i32::try_from(prefix.len())
                .map_err(|_| StoreError::Invalid("prefix exceeds limit"))?;
            query = query.filter(
                Expr::expr(Func::cust(Alias::new("substr")).args([
                    Expr::col(document::Column::Id).into(),
                    Expr::val(1).into(),
                    Expr::val(length).into(),
                ]))
                .eq(prefix),
            );
        }
        if let Some(after) = after {
            ensure_key(kind, after)?;
            query = query.filter(if descending {
                document::Column::Id.lt(after)
            } else {
                document::Column::Id.gt(after)
            });
        }
        let mut rows = query
            .stream(&self.database)
            .await
            .map_err(|_| StoreError::Database)?;
        let mut documents: Vec<Document> = Vec::new();
        let mut bytes = 0;
        while let Some(row) = rows.try_next().await.map_err(|_| StoreError::Database)? {
            let size = ensure_value(&row.body).map_err(|_| StoreError::Database)?;
            if documents.len() as u64 == limit || bytes + size > MAX_BATCH_BYTES {
                return Ok(Page {
                    next: documents.last().map(|document| document.id.clone()),
                    documents,
                });
            }
            bytes += size;
            documents.push(convert(row)?);
        }
        Ok(Page {
            documents,
            next: None,
        })
    }
}

fn convert(row: document::Model) -> Result<Document, StoreError> {
    ensure_key(&row.kind, &row.id).map_err(|_| StoreError::Database)?;
    ensure_value(&row.body).map_err(|_| StoreError::Database)?;
    let revision = u64::try_from(row.revision).map_err(|_| StoreError::Database)?;
    if revision == 0 {
        return Err(StoreError::Database);
    }
    Ok(Document {
        kind: row.kind,
        id: row.id,
        revision,
        value: row.body,
    })
}
