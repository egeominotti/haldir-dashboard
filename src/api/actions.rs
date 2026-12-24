use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ApiError, App, fleet::source};
use crate::actions::journal::Entry;
use crate::actions::plan::sentence;
use crate::actions::target::Target;
use crate::actions::{Action, Outcome};
use crate::lookup::{self, Lookup};
use crate::source::file::Digest;

#[derive(Deserialize)]
pub struct PrepareBody {
    nodes: Vec<String>,
    action: Action,
}

pub async fn prepare(State(app): State<App>, Json(body): Json<PrepareBody>) -> Result<Json<Value>, ApiError> {
    let mut nodes = Vec::new();
    for id in body.nodes {
        let source = source(&app, &id).await?;
        if !nodes.iter().any(|(known, _)| *known == id) {
            nodes.push((id, source));
        }
    }
    if nodes.is_empty() {
        return Err(ApiError::invalid("Choose at least one node."));
    }
    if matches!(body.action, Action::Configure { .. }) && nodes.len() > 1 {
        return Err(ApiError::invalid("A configuration belongs to one node."));
    }
    let plan = app.engine.prepare(body.action, nodes).await;
    plan.map(Json).map_err(|text| ApiError(StatusCode::INTERNAL_SERVER_ERROR, text))
}

#[derive(Deserialize)]
pub struct RunBody {
    id: String,
}

pub async fn run(State(app): State<App>, Json(body): Json<RunBody>) -> Result<Json<Vec<Outcome>>, ApiError> {
    app.engine.run(&body.id).await.map(Json).map_err(|text| ApiError(StatusCode::CONFLICT, text))
}

pub async fn activity(State(app): State<App>) -> Json<Vec<Entry>> {
    Json(app.engine.activity())
}

#[derive(Deserialize)]
pub struct AddressQuery {
    q: String,
}

pub async fn address(
    State(app): State<App>,
    Query(query): Query<AddressQuery>,
) -> Result<Json<Lookup>, ApiError> {
    let target = Target::parse(&query.q).map_err(|text| ApiError(StatusCode::BAD_REQUEST, text))?;
    Ok(Json(lookup::lookup(&app.fleet, target)))
}

#[derive(Serialize)]
pub struct ConfigText {
    text: String,
    base: Digest,
}

/// Haldir keeps its keys elsewhere, but the file can hold private addresses: it is read only
/// when a person opens it.
pub async fn config(State(app): State<App>, Path(id): Path<String>) -> Result<Json<ConfigText>, ApiError> {
    let text = source(&app, &id).await?.read_config().await;
    let text = text.map_err(|why| ApiError(StatusCode::BAD_GATEWAY, sentence(why)))?;
    Ok(Json(ConfigText { base: Digest::of(&text), text }))
}
