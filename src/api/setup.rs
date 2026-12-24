use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, App};
use crate::nodes::{AddError, Nodes, Probe};

#[derive(Serialize)]
pub struct Hosts {
    /// Aliases from the ssh configuration.
    hosts: Vec<String>,
    /// The nodes already watched.
    configured: Vec<String>,
}

pub async fn hosts(State(app): State<App>) -> Json<Hosts> {
    let mut configured: Vec<String> = app.sources.read().await.keys().cloned().collect();
    configured.sort();
    Json(Hosts { hosts: app.nodes.map(|n| n.hosts()).unwrap_or_default(), configured })
}

#[derive(Deserialize)]
pub struct ProbeBody {
    host: String,
}

pub async fn probe(State(app): State<App>, Json(body): Json<ProbeBody>) -> Result<Json<Probe>, ApiError> {
    let probe = nodes(app)?.probe(&body.host).await;
    probe.map(Json).map_err(|text| ApiError(StatusCode::BAD_REQUEST, text))
}

#[derive(Deserialize)]
pub struct NodesBody {
    hosts: Vec<String>,
}

pub async fn add(State(app): State<App>, Json(body): Json<NodesBody>) -> Result<StatusCode, ApiError> {
    nodes(app)?.add(&body.hosts).await.map_err(|err| match err {
        AddError::Invalid(text) => ApiError(StatusCode::BAD_REQUEST, text),
        AddError::NotSaved(text) => ApiError(StatusCode::CONFLICT, text),
    })?;
    Ok(StatusCode::NO_CONTENT)
}

fn nodes(app: App) -> Result<Arc<Nodes>, ApiError> {
    let demo = || ApiError(StatusCode::CONFLICT, "This is a demo. Start without --demo to add nodes.".into());
    app.nodes.ok_or_else(demo)
}
