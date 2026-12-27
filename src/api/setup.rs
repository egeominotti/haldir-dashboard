use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, App, actions::explain};
use crate::config::NodeConfig;
use crate::nodes::{AddError, Nodes, Probe};

#[derive(Serialize)]
pub struct Hosts {
    /// Aliases from the ssh configuration.
    hosts: Vec<String>,
    /// The nodes already watched.
    configured: Vec<String>,
    /// What the file says about each of them.
    nodes: Vec<NodeConfig>,
    /// Why the file cannot be read now.
    problem: Option<String>,
}

pub async fn hosts(State(app): State<App>) -> Json<Hosts> {
    let mut configured: Vec<String> = app.sources.read().await.keys().cloned().collect();
    configured.sort();
    let read = app.nodes.as_ref().map_or(Ok(Vec::new()), |n| n.configured());
    let (nodes, problem) = read.map_or_else(|why| (Vec::new(), Some(why)), |nodes| (nodes, None));
    Json(Hosts { hosts: app.nodes.map(|n| n.hosts()).unwrap_or_default(), configured, nodes, problem })
}

#[derive(Deserialize)]
pub struct ProbeBody {
    host: String,
}

pub async fn probe(State(app): State<App>, Json(body): Json<ProbeBody>) -> Result<Json<Probe>, ApiError> {
    let probe = nodes(app)?.probe(&body.host).await;
    let mut probe = probe.map_err(|text| ApiError(StatusCode::BAD_REQUEST, text))?;
    // Here only the person tries again.
    probe.error = probe.error.map(|text| text.trim_end_matches(" Trying again.").to_owned());
    Ok(Json(probe))
}

#[derive(Deserialize)]
pub struct NodesBody {
    hosts: Vec<String>,
}

pub async fn add(State(app): State<App>, Json(body): Json<NodesBody>) -> Result<StatusCode, ApiError> {
    answer(nodes(app)?.add(&body.hosts).await)
}

/// Tries a lost node again now, for the person who has just repaired it.
pub async fn connect(State(app): State<App>, Path(host): Path<String>) -> Result<StatusCode, ApiError> {
    if nodes(app)?.connect(&host).await {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "There is no node with this name.".into()))
    }
}

pub async fn remove(State(app): State<App>, Path(host): Path<String>) -> Result<StatusCode, ApiError> {
    answer(nodes(app)?.remove(&host).await)
}

pub async fn update(
    State(app): State<App>,
    body: Result<Json<NodeConfig>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(node) = body.map_err(|err| ApiError(StatusCode::BAD_REQUEST, explain(&err)))?;
    answer(nodes(app)?.update(&node).await)
}

fn answer(done: Result<(), AddError>) -> Result<StatusCode, ApiError> {
    done.map(|()| StatusCode::NO_CONTENT).map_err(|err| match err {
        AddError::Invalid(text) => ApiError(StatusCode::BAD_REQUEST, text),
        AddError::NotSaved(text) => ApiError(StatusCode::CONFLICT, text),
    })
}

pub(super) fn nodes(app: App) -> Result<Arc<Nodes>, ApiError> {
    let demo = || ApiError(StatusCode::CONFLICT, "This is a demo. Start without --demo to add nodes.".into());
    app.nodes.ok_or_else(demo)
}
