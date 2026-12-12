use axum::{
    Json,
    extract::{Query, State},
};
use gatehouse_wire::ThreadSearchPage;
use mochiba_extractors::Actor;
use mochiba_sessions::SessionAdmission;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    q: String,
    after: Option<String>,
}

pub async fn search(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(request): Query<Search>,
) -> Result<Json<ThreadSearchPage>, ServerError> {
    let query = request.q.trim();
    if !(2..=128).contains(&query.chars().count())
        || query.chars().any(char::is_control)
        || request.after.as_ref().is_some_and(|s| {
            s.len() > 95
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-/".contains(&b))
        })
    {
        return Err(ServerError::Invalid);
    }
    let mut hits = Vec::new();
    let mut visibility = std::collections::BTreeMap::new();
    let mut after = request.after;
    loop {
        let page = server
            .store
            .search_threads(actor.actor_id, query, after.as_deref())
            .await?;
        for hit in page.hits {
            let allowed = if let Some(allowed) = visibility.get(&hit.session_id) {
                *allowed
            } else {
                let allowed = match server.session(&actor, &hit.session_id.to_string()).await {
                    Ok(_) => true,
                    Err(ServerError::Forbidden | ServerError::NotFound) => false,
                    Err(error) => return Err(error),
                };
                visibility.insert(hit.session_id, allowed);
                allowed
            };
            if allowed {
                hits.push(hit);
                if hits.len() == 21 {
                    hits.pop();
                    let next = hits.last().map(|hit| hit.cursor.clone());
                    return Ok(Json(ThreadSearchPage { hits, next }));
                }
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(Json(ThreadSearchPage { hits, next: None }));
        }
    }
}
