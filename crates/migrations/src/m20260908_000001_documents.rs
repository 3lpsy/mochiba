use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Documents::Table)
                    .col(ColumnDef::new(Documents::Kind).string_len(64).not_null())
                    .col(ColumnDef::new(Documents::Id).string_len(128).not_null())
                    .col(ColumnDef::new(Documents::Revision).big_integer().not_null())
                    .col(ColumnDef::new(Documents::Body).json_binary().not_null())
                    .col(
                        ColumnDef::new(Documents::IsDeleted)
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .primary_key(Index::create().col(Documents::Kind).col(Documents::Id))
                    .check(Expr::col(Documents::Revision).gt(0))
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(Documents::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum Documents {
    #[sea_orm(iden = "gatehouse_documents")]
    Table,
    Kind,
    Id,
    Revision,
    Body,
    IsDeleted,
}
