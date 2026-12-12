use super::accumulator::{ReportAccumulator, SessionRollupInput, extract_session_totals};
use super::attribution::{lookup_username, parse_actor_filter, resolve_attribution};
use super::scan::scan_session_events;
use super::types::{BillingMode, RateCardRef, ReportQuery, ReportScope, UsageReport};
use axum::{
    Json,
    extract::{Query, State},
};
use gatehouse_wire::{ActorId, HarnessKind};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
use orch_usage::RateCard;
use std::collections::BTreeMap;

const DEFAULT_SESSION_LIMIT: usize = 200;
const MAX_SESSION_LIMIT: usize = 500;
const MAX_SESSIONS_SCANNED: usize = 2_000;

struct ValidatedFilters {
    since: Option<u64>,
    until: Option<u64>,
    user_filter: Option<ActorId>,
    provider_account_id: Option<String>,
    model: Option<String>,
    harness: Option<HarnessKind>,
    ratecard: Option<RateCardRef>,
    limit: usize,
    scope: ReportScope,
}

/// Authorized cross-session aggregate usage and spend report.
/// Non-admins are strictly scoped to their own sessions; admins may aggregate across all users.
pub async fn report(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<ReportQuery>,
) -> Result<Json<UsageReport>, ServerError> {
    let filters = validate_filters(&server, &actor, query).await?;
    let mut accumulator = ReportAccumulator::default();
    let mut usernames = BTreeMap::<ActorId, Option<String>>::new();
    let mut cursor = None;
    let mut scanned = 0usize;
    let mut matched = 0usize;
    let mut is_truncated = false;

    'sessions: loop {
        let page = server
            .store
            .list_page("sessions", cursor.as_deref(), 100)
            .await?;
        for document in page.documents {
            if scanned >= MAX_SESSIONS_SCANNED {
                is_truncated = true;
                break 'sessions;
            }
            scanned += 1;
            let session: SessionRecord =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if !matches_session_prefix(&session, &filters) {
                continue;
            }
            let attribution = resolve_attribution(&server, &session.id.to_string()).await?;
            if filters
                .provider_account_id
                .as_deref()
                .is_some_and(|wanted| attribution.account_id.as_deref() != Some(wanted))
            {
                continue;
            }
            let card = (attribution.billing_mode == BillingMode::Api)
                .then(|| filters.ratecard.as_ref().map(|item| &item.value))
                .flatten();
            let scan =
                scan_session_events(&server, &session, filters.since, filters.until, card).await?;
            if !scan.is_in_window {
                continue;
            }
            let model = scan
                .model
                .or_else(|| session.start.request.options.model.clone())
                .unwrap_or_else(|| "unknown".to_owned());
            if filters
                .model
                .as_deref()
                .is_some_and(|wanted| wanted != model)
            {
                continue;
            }
            if matched >= filters.limit {
                is_truncated = true;
                break 'sessions;
            }
            matched += 1;
            is_truncated |= scan.is_truncated;
            let (tokens, estimate) =
                extract_session_totals(&scan.summary).map_err(|_| ServerError::Unavailable)?;
            let username = lookup_username(&server, &mut usernames, session.owner_id).await?;
            accumulator
                .add(&SessionRollupInput {
                    user_id: session.owner_id,
                    username,
                    harness: session.start.request.harness,
                    model,
                    account_id: attribution.account_id,
                    account_label: attribution.account_label,
                    provider_id: attribution.provider_id,
                    is_retired: attribution.is_retired,
                    billing_mode: attribution.billing_mode,
                    coverage: scan.summary.coverage,
                    observations: scan.summary.reports,
                    tokens,
                    estimate,
                })
                .map_err(|_| ServerError::Unavailable)?;
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }

    Ok(Json(accumulator.finish(
        filters.scope,
        is_truncated,
        scanned as u64,
        matched as u64,
        filters.ratecard,
    )))
}

async fn validate_filters(
    server: &Gatehouse,
    actor: &Principal,
    query: ReportQuery,
) -> Result<ValidatedFilters, ServerError> {
    if let (Some(since), Some(until)) = (query.since, query.until)
        && since > until
    {
        return Err(ServerError::Invalid);
    }
    let requested_user = parse_actor_filter(query.user_id.as_deref())?;
    let user_filter = if actor.is_admin {
        requested_user
    } else {
        if let Some(requested) = requested_user
            && requested != actor.actor_id
        {
            return Err(ServerError::Forbidden);
        }
        Some(actor.actor_id)
    };
    if let Some(account_id) = query.provider_account_id.as_deref() {
        mochiba_state::service::ensure_name(account_id)?;
    }
    if let Some(model) = query.model.as_deref()
        && (model.trim().is_empty() || model.len() > 256 || model.chars().any(char::is_control))
    {
        return Err(ServerError::Invalid);
    }
    let limit = match query.limit {
        Some(0) => return Err(ServerError::Invalid),
        Some(value) if value > MAX_SESSION_LIMIT => return Err(ServerError::Invalid),
        Some(value) => value,
        None => DEFAULT_SESSION_LIMIT,
    };
    let ratecard = if let Some(id) = query.ratecard.as_deref() {
        mochiba_state::service::ensure_name(id)?;
        let (document, value): (_, RateCard) = server.document("ratecards", id).await?;
        Some(RateCardRef {
            id: document.id,
            revision: document.revision,
            value,
        })
    } else {
        None
    };
    let scope = if actor.is_admin {
        ReportScope::Organization
    } else {
        ReportScope::Own
    };
    Ok(ValidatedFilters {
        since: query.since,
        until: query.until,
        user_filter,
        provider_account_id: query.provider_account_id,
        model: query.model,
        harness: query.harness,
        ratecard,
        limit,
        scope,
    })
}

fn matches_session_prefix(session: &SessionRecord, filters: &ValidatedFilters) -> bool {
    filters
        .user_filter
        .is_none_or(|owner| session.owner_id == owner)
        && filters
            .harness
            .is_none_or(|harness| session.start.request.harness == harness)
}
