use std::time::Duration;

use gatehouse_orm::document;
use sea_orm::{
    ColumnTrait, DatabaseTransaction, DbErr, EntityTrait, QueryFilter, Set, TransactionTrait,
};

use crate::validation::ensure_changes;
use crate::{Change, ChangeResult, Store, StoreError};

enum AttemptError {
    Conflict,
    Database(DbErr),
}
impl From<DbErr> for AttemptError {
    fn from(error: DbErr) -> Self {
        Self::Database(error)
    }
}

impl Store {
    /// Commit the entire batch or none of it. Duplicate keys within a batch are rejected.
    pub async fn apply(&self, changes: Vec<Change>) -> Result<Vec<ChangeResult>, StoreError> {
        ensure_changes(&changes)?;
        for attempt in 0..4 {
            match self.apply_once(&changes).await {
                Ok(result) => return Ok(result),
                Err(AttemptError::Conflict) => return Err(StoreError::Conflict),
                Err(AttemptError::Database(error)) => {
                    if is_unique_conflict(&error) {
                        return Err(StoreError::Conflict);
                    }
                    if attempt < 3 && is_retryable(&error) {
                        tokio::time::sleep(Duration::from_millis(10 << attempt)).await;
                        continue;
                    }
                    return Err(StoreError::Database);
                }
            }
        }
        Err(StoreError::Database)
    }

    async fn apply_once(&self, changes: &[Change]) -> Result<Vec<ChangeResult>, AttemptError> {
        let transaction = self.database.begin().await?;
        let mut results = Vec::with_capacity(changes.len());
        for change in changes {
            match apply_change(&transaction, change).await {
                Ok(revision) => results.push(ChangeResult {
                    kind: change.kind.clone(),
                    id: change.id.clone(),
                    revision,
                }),
                Err(error) => {
                    transaction.rollback().await?;
                    return Err(error);
                }
            }
        }
        transaction.commit().await?;
        Ok(results)
    }
}

async fn apply_change(
    transaction: &DatabaseTransaction,
    change: &Change,
) -> Result<Option<u64>, AttemptError> {
    if let Some(expected) = change.expected_revision {
        let revision = expected + 1;
        let result = document::Entity::update_many()
            .set(document::ActiveModel {
                revision: Set(i64::try_from(revision).map_err(|_| AttemptError::Conflict)?),
                body: Set(change.value.clone().unwrap_or(serde_json::Value::Null)),
                is_deleted: Set(change.value.is_none()),
                ..Default::default()
            })
            .filter(document::Column::Kind.eq(&change.kind))
            .filter(document::Column::Id.eq(&change.id))
            .filter(
                document::Column::Revision
                    .eq(i64::try_from(expected).map_err(|_| AttemptError::Conflict)?),
            )
            .filter(document::Column::IsDeleted.eq(false))
            .exec(transaction)
            .await?;
        if result.rows_affected != 1 {
            return Err(AttemptError::Conflict);
        }
        return Ok(change.value.as_ref().map(|_| revision));
    }
    let existing = document::Entity::find_by_id((change.kind.clone(), change.id.clone()))
        .one(transaction)
        .await?;
    let Some(existing) = existing else {
        document::Entity::insert(document::ActiveModel {
            kind: Set(change.kind.clone()),
            id: Set(change.id.clone()),
            revision: Set(1),
            body: Set(change.value.clone().ok_or(AttemptError::Conflict)?),
            is_deleted: Set(false),
        })
        .exec(transaction)
        .await?;
        return Ok(Some(1));
    };
    if !existing.is_deleted {
        return Err(AttemptError::Conflict);
    }
    let revision = existing
        .revision
        .checked_add(1)
        .ok_or(AttemptError::Conflict)?;
    let result = document::Entity::update_many()
        .set(document::ActiveModel {
            revision: Set(revision),
            body: Set(change.value.clone().ok_or(AttemptError::Conflict)?),
            is_deleted: Set(false),
            ..Default::default()
        })
        .filter(document::Column::Kind.eq(&change.kind))
        .filter(document::Column::Id.eq(&change.id))
        .filter(document::Column::Revision.eq(existing.revision))
        .filter(document::Column::IsDeleted.eq(true))
        .exec(transaction)
        .await?;
    if result.rows_affected != 1 {
        return Err(AttemptError::Conflict);
    }
    Ok(Some(
        u64::try_from(revision).map_err(|_| AttemptError::Conflict)?,
    ))
}

fn is_unique_conflict(error: &DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

fn is_retryable(error: &DbErr) -> bool {
    // Inspect errors only for classification. SQL, URLs and document values never enter public errors.
    let message = error.to_string().to_ascii_lowercase();
    message.contains("database is locked")
        || message.contains("database table is locked")
        || message.contains("deadlock detected")
        || message.contains("could not serialize access")
}
