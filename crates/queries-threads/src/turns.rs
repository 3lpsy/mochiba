use gatehouse_wire::SessionId;
use sea_orm::{ConnectionTrait, DbErr, Statement};

/// A rejected command cannot start a turn. A delivered turn settles when its completion arrives.
pub async fn has_pending_turn(
    db: &impl ConnectionTrait,
    session: SessionId,
) -> Result<bool, DbErr> {
    let id = session.to_string();
    let sql = include_str!("pending.sql");
    let row = db
        .query_one(Statement::from_sql_and_values(
            db.get_database_backend(),
            sql,
            [format!("{id}-").into(), format!("{id}.").into(), id.into()],
        ))
        .await?;
    Ok(row.is_some())
}
