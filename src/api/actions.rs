use axum::Json;
use axum::extract::rejection::JsonRejection;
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

pub async fn prepare(
    State(app): State<App>,
    body: Result<Json<PrepareBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|err| ApiError(StatusCode::BAD_REQUEST, explain(&err)))?;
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

/// The reason alone, without the position in the JSON that nobody typed.
fn explain(err: &JsonRejection) -> String {
    let text = err.body_text();
    let text = text.rsplit("target type: ").next().unwrap_or_default();
    let text = text.strip_prefix("action: ").unwrap_or(text);
    sentence(text.split(" at line ").next().unwrap_or_default().to_owned())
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
