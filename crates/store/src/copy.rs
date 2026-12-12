use std::path::Path;

use sea_orm::{ConnectionTrait, DbBackend, Statement};

use crate::{DatabaseFailure, Store, StoreError};

impl Store {
    /// Write the whole `SQLite` database into `target`, an empty or missing file, from one read
    /// snapshot. Writers are not blocked under WAL; under the rollback journal they wait.
    pub async fn copy_into(&self, target: &Path) -> Result<(), StoreError> {
        if self.database.get_database_backend() != DbBackend::Sqlite {
            return Err(StoreError::Invalid("a database copy needs SQLite"));
        }
        let target = target
            .to_str()
            .filter(|path| Path::new(path).is_absolute() && !path.contains('\0'))
            .ok_or(StoreError::Invalid(
                "the copy path must be absolute and UTF-8",
            ))?;
        let copy =
            Statement::from_sql_and_values(DbBackend::Sqlite, "VACUUM INTO ?", [target.into()]);
        self.database
            .execute(copy)
            .await
            .map(|_| ())
            .map_err(|error| StoreError::Copy(DatabaseFailure::new(&error, "")))
    }
}
