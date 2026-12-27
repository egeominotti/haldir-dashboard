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
    /// Separated by commas.
    named: Option<String>,
    before: Option<u64>,
    limit: Option<usize>,
}

impl EventsQuery {
    pub(super) fn filter(self, limit: usize) -> EventFilter {
        EventFilter {
            from: self.from,
            to: self.to,
            node: self.node,
            verdict: self.verdict,
            actor: self.actor,
            text: self.q.filter(|text| !text.is_empty()),
            named: self.named.iter().flat_map(|n| n.split(',')).take(100).map(str::to_owned).collect(),
            before: self.before,
            limit,
        }
    }
}

pub async fn events(State(app): State<App>, Query(q): Query<EventsQuery>) -> Json<EventPage> {
    let limit = q.limit.unwrap_or(200).clamp(1, 500);
    Json(query::events(&app.fleet, &q.filter(limit)))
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
