use sea_orm_migration::prelude::*;

use crate::m20260908_000001_documents;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(m20260908_000001_documents::Migration)]
    }
}
