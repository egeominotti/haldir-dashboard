use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::Deserialize;

use super::{ApiError, App};
use crate::model::Verdict;
use crate::query::{self, Actor, Attackers, EventFilter, EventPage, FlowLink, Rank, Series};

type Reply<T> = Result<Json<T>, ApiError>;

#[derive(Deserialize)]
pub struct EventsQuery {
    from: Option<u64>,
    to: Option<u64>,
    node: Option<String>,
    verdict: Option<Verdict>,
    actor: Option<String>,
    q: Option<String>,
    before: Option<u64>,
    limit: Option<usize>,
}

pub async fn events(State(app): State<App>, Query(q): Query<EventsQuery>) -> Json<EventPage> {
    let filter = EventFilter {
        from: q.from,
        to: q.to,
        node: q.node,
        verdict: q.verdict,
        actor: q.actor,
        text: q.q.filter(|text| !text.is_empty()),
        before: q.before,
        limit: q.limit.unwrap_or(200).clamp(1, 500),
    };
    Json(query::events(&app.fleet, &filter))
}

#[derive(Deserialize)]
pub struct WindowQuery {
    from: u64,
    to: u64,
    buckets: Option<usize>,
    node: Option<String>,
    limit: Option<usize>,
    sort: Option<Rank>,
}

impl WindowQuery {
    fn check(&self) -> Result<(), ApiError> {
        if self.from < self.to {
            Ok(())
        } else {
            Err(ApiError::invalid("The window must start before it ends."))
        }
    }
}

pub async fn series(State(app): State<App>, Query(q): Query<WindowQuery>) -> Reply<Series> {
    q.check()?;
    let buckets = q.buckets.unwrap_or(96);
    if !(1..=1440).contains(&buckets) {
        return Err(ApiError::invalid("Ask for 1 to 1440 buckets."));
    }
    Ok(Json(query::series(&app.fleet, q.from, q.to, buckets)))
}

pub async fn flow(State(app): State<App>, Query(q): Query<WindowQuery>) -> Reply<Vec<FlowLink>> {
    q.check()?;
    Ok(Json(query::flow(&app.fleet, q.from, q.to, q.node.as_deref())))
}

pub async fn attackers(State(app): State<App>, Query(q): Query<WindowQuery>) -> Reply<Attackers> {
    q.check()?;
    let limit = q.limit.unwrap_or(24).clamp(1, 60);
    Ok(Json(query::attackers(&app.fleet, q.from, q.to, q.node.as_deref(), q.sort.unwrap_or_default(), limit)))
}

#[derive(Deserialize)]
pub struct ActorQuery {
    id: String,
}

pub async fn actor(State(app): State<App>, Query(q): Query<ActorQuery>) -> Reply<Actor> {
    let gone = || ApiError(StatusCode::NOT_FOUND, "No events from this address are in memory.".into());
    query::actor(&app.fleet, &q.id).map(Json).ok_or_else(gone)
}
