//! Read-only, owner-scoped search of conversation messages.
use gatehouse_wire::{ActorId, SessionId, ThreadSearchHit, ThreadSearchPage};
use sea_orm::{ConnectionTrait, DbBackend, DbErr, FromQueryResult, Statement};

#[derive(FromQueryResult)]
struct Hit {
    session_id: String,
    source: String,
    cursor: String,
    snippet: String,
}

pub async fn search(
    db: &impl ConnectionTrait,
    actor: ActorId,
    query: &str,
    after: Option<&str>,
) -> Result<ThreadSearchPage, DbErr> {
    let backend = db.get_database_backend();
    // Both JSON backends accept ->>. SQLite names its substring-position function differently.
    let position = match backend {
        DbBackend::Sqlite => "instr(lower(text), lower($2))",
        DbBackend::Postgres => "strpos(lower(text), lower($2))",
        DbBackend::MySql => return Err(DbErr::Custom("unsupported search backend".into())),
    };
    let sql = include_str!("search.sql").replace("MATCH_POSITION", position);
    let statement = Statement::from_sql_and_values(
        backend,
        sql,
        [
            actor.to_string().into(),
            query.to_owned().into(),
            after.unwrap_or("").to_owned().into(),
        ],
    );
    let mut rows = Hit::find_by_statement(statement).all(db).await?;
    let next = (rows.len() > 20).then(|| rows[19].cursor.clone());
    rows.truncate(20);
    let hits = rows
        .into_iter()
        .map(|h| {
            Ok(ThreadSearchHit {
                session_id: h
                    .session_id
                    .parse::<SessionId>()
                    .map_err(|_| DbErr::Custom("invalid stored session".into()))?,
                cursor: h.cursor,
                source: h.source,
                snippet: h.snippet,
            })
        })
        .collect::<Result<_, DbErr>>()?;
    Ok(ThreadSearchPage { hits, next })
}

mod turns;
pub use turns::has_pending_turn;
