use gatehouse_orm::document;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect};

use crate::validation::{MAX_LIST_LIMIT, ensure_kind};
use crate::{Store, StoreError};

impl Store {
    /// Physically removes soft-deleted tombstones for a kind, bounded by `limit`.
    pub async fn purge_deleted(&self, kind: &str, limit: u64) -> Result<u64, StoreError> {
        ensure_kind(kind)?;
        if !(1..=MAX_LIST_LIMIT).contains(&limit) {
            return Err(StoreError::Invalid(
                "purge limit must be between 1 and 1000",
            ));
        }
        let ids: Vec<String> = document::Entity::find()
            .filter(document::Column::Kind.eq(kind))
            .filter(document::Column::IsDeleted.eq(true))
            .order_by_asc(document::Column::Id)
            .limit(limit)
            .all(&self.database)
            .await
            .map_err(|_| StoreError::Database)?
            .into_iter()
            .map(|row| row.id)
            .collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let result = document::Entity::delete_many()
            .filter(document::Column::Kind.eq(kind))
            .filter(document::Column::IsDeleted.eq(true))
            .filter(document::Column::Id.is_in(ids))
            .exec(&self.database)
            .await
            .map_err(|_| StoreError::Database)?;
        Ok(result.rows_affected)
    }
}
