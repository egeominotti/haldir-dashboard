use std::net::IpAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ApiError, App};
use crate::query::{self, Bans};
use crate::source::{ReadCommand, SafeUri, Source, SourceError};
use crate::trapped::{self, Trapped};

pub async fn bans(State(app): State<App>) -> Json<Bans> {
    Json(query::bans(&app.fleet))
}

pub async fn trapped(State(app): State<App>) -> Json<Trapped> {
    Json(trapped::trapped(&app.fleet))
}

/// One node's answer. A node that fails does not hide the others.
#[derive(Serialize)]
pub struct Answer {
    node: String,
    ok: bool,
    error: Option<String>,
    data: Option<Value>,
}

/// Fields of a canary the browser may see. Tokens and secrets stay on the node.
const CANARY_FIELDS: [&str; 5] = ["id_hex", "kind", "source", "status", "created_at_ms"];

pub async fn canaries(State(app): State<App>) -> Json<Vec<Answer>> {
    let mut answers = ask_all(&app, &ReadCommand::Canaries).await;
    for item in answers.iter_mut().filter_map(|a| a.data.as_mut()?.as_array_mut()).flatten() {
        if let Some(object) = item.as_object_mut() {
            object.retain(|key, _| CANARY_FIELDS.contains(&key.as_str()));
        }
    }
    Json(answers)
}

pub async fn mesh(State(app): State<App>) -> Json<Vec<Answer>> {
    Json(ask_all(&app, &ReadCommand::Mesh).await)
}

pub async fn campaigns(State(app): State<App>) -> Json<Vec<Answer>> {
    let mut answers = ask_all(&app, &ReadCommand::Report).await;
    for answer in &mut answers {
        answer.data = answer.data.as_mut().and_then(|d| d.get_mut("coordinated_campaigns")).map(Value::take);
    }
    Json(answers)
}

pub async fn doctor(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(ask(&*source(&app, &id).await?, &ReadCommand::Doctor).await?))
}

#[derive(Deserialize)]
pub struct CheckBody {
    uri: String,
    ip: Option<IpAddr>,
}

pub async fn check(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(body): Json<CheckBody>,
) -> Result<Json<Value>, ApiError> {
    let command = ReadCommand::Check { uri: SafeUri::parse(&body.uri)?, ip: body.ip };
    Ok(Json(ask(&*source(&app, &id).await?, &command).await?))
}

pub(super) async fn source(app: &App, id: &str) -> Result<Arc<Source>, ApiError> {
    let missing = || ApiError(StatusCode::NOT_FOUND, "There is no node with this name.".into());
    app.sources.read().await.get(id).cloned().ok_or_else(missing)
}

async fn ask(source: &Source, command: &ReadCommand) -> Result<Value, SourceError> {
    let text = source.query(command).await?;
    serde_json::from_str(&text)
        .map_err(|_| SourceError::Unavailable("The node answered with something that is not JSON.".into()))
}

async fn ask_all(app: &App, command: &ReadCommand) -> Vec<Answer> {
    let mut sources: Vec<(String, Arc<Source>)> =
        app.sources.read().await.iter().map(|(id, s)| (id.clone(), Arc::clone(s))).collect();
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    join_all(sources.into_iter().map(|(node, source)| async move {
        match ask(&source, command).await {
            Ok(data) => Answer { node, ok: true, error: None, data: Some(data) },
            Err(err) => Answer { node, ok: false, error: Some(err.to_string()), data: None },
        }
    }))
    .await
}
