use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use futures_util::future::join_all;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ApiError, App, actions::explain};
use crate::letters::{self, Letter};
use crate::parse::clean;
use crate::query::{self, Bans};
use crate::source::peers::plain_reason;
use crate::source::{Header, Method, ROWS, ReadCommand, Request, SafeText, SafeUri, Source, SourceError};
use crate::trapped::{self, Trapped};

pub async fn bans(State(app): State<App>) -> Json<Bans> {
    Json(query::bans(&app.fleet))
}

pub async fn trapped(State(app): State<App>) -> Json<Trapped> {
    Json(trapped::trapped(&app.fleet))
}

/// Texts inside an answer are shown on a page, so nothing in them may hide or move other text.
fn cleaned(value: &mut Value) {
    match value {
        Value::String(text) => *text = clean(text, 600),
        Value::Array(items) => items.iter_mut().for_each(cleaned),
        Value::Object(fields) => fields.values_mut().for_each(cleaned),
        _ => {}
    }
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
    let mut answers = ask_all(&app, &ReadCommand::Mesh).await;
    let stopped: Vec<Arc<str>> = app.fleet.nodes().into_iter().filter(|n| n.stopped).map(|n| n.id).collect();
    for answer in &mut answers {
        // The command answers all the same, and blames the peers.
        if stopped.iter().any(|id| **id == *answer.node) {
            let error = Some(format!("Haldir does not answer on {}.", answer.node));
            *answer = Answer { node: std::mem::take(&mut answer.node), ok: false, error, data: None };
        }
        let peers = answer.data.as_mut().and_then(|d| d.get_mut("peers")).and_then(Value::as_array_mut);
        for error in peers.into_iter().flatten().filter_map(|p| p.get_mut("error")) {
            if let Some(detail) = error.as_str() {
                *error = plain_reason(detail).into();
            }
        }
    }
    Json(answers)
}

/// What a node tried to pass on and gave up.
pub async fn deliveries(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Json<Vec<Letter>>, ApiError> {
    let text = source(&app, &id).await?.query(&ReadCommand::DeadLetters).await?;
    let list = letters::letters(&text);
    list.map(Json)
        .ok_or_else(|| ApiError(StatusCode::BAD_GATEWAY, "The node answered with something else.".into()))
}

/// What is needed to link nodes: a program on this computer, and where each node can be reached.
#[derive(Serialize)]
pub struct MeshStart {
    /// Version of the `haldir` program here.
    tool: Option<String>,
    problem: Option<String>,
    addresses: BTreeMap<String, Vec<IpAddr>>,
}

pub async fn mesh_start(State(app): State<App>) -> Json<MeshStart> {
    let tool = match app.engine.keys() {
        Some(keys) => keys.tool().await,
        None => Err("a demo has no mesh".into()),
    };
    let sources: Vec<(String, Arc<Source>)> =
        app.sources.read().await.iter().map(|(id, s)| (id.clone(), Arc::clone(s))).collect();
    let ask = sources.iter().map(|(id, source)| async move {
        let found = match source.remote() {
            Some(node) if node.ready().is_ok() => node.addresses().await,
            _ => Vec::new(),
        };
        (id.clone(), found)
    });
    let addresses = join_all(ask).await.into_iter().collect();
    let (tool, problem) = match tool {
        Ok(version) => (Some(version), None),
        Err(why) => (None, Some(crate::actions::plan::sentence(why))),
    };
    Json(MeshStart { tool, problem, addresses })
}

pub async fn campaigns(State(app): State<App>) -> Json<Vec<Answer>> {
    /// The rest of a report can take a hundred megabytes for each node, and is skipped.
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Report {
        coordinated_campaigns: Option<Value>,
    }
    let command = ReadCommand::Report { hours: 24, rows: ROWS };
    let answers = ask_all_for(&app, &command, |report: Report| report.coordinated_campaigns).await;
    Json(answers)
}

pub async fn doctor(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>, ApiError> {
    Ok(Json(ask(&*source(&app, &id).await?, &ReadCommand::Doctor).await?))
}

#[derive(Deserialize)]
pub struct CheckBody {
    uri: String,
    ip: Option<IpAddr>,
    #[serde(default)]
    method: Method,
    #[serde(default)]
    headers: Vec<Header>,
    body: Option<SafeText>,
    answer: Option<SafeText>,
}

pub async fn check(
    State(app): State<App>,
    Path(id): Path<String>,
    body: Result<Json<CheckBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|err| ApiError(StatusCode::BAD_REQUEST, explain(&err)))?;
    let CheckBody { uri, ip, method, headers, body, answer } = body;
    if headers.len() > 32 {
        return Err(ApiError::invalid("Try with at most 32 headers."));
    }
    let request = Request { uri: SafeUri::parse(&uri)?, ip, method, headers, body, answer };
    let command = ReadCommand::Check(Box::new(request));
    Ok(Json(ask(&*source(&app, &id).await?, &command).await?))
}

pub(super) async fn source(app: &App, id: &str) -> Result<Arc<Source>, ApiError> {
    let missing = || ApiError(StatusCode::NOT_FOUND, "There is no node with this name.".into());
    app.sources.read().await.get(id).cloned().ok_or_else(missing)
}

async fn ask(source: &Source, command: &ReadCommand) -> Result<Value, SourceError> {
    let mut value = read(source, command).await?;
    cleaned(&mut value);
    Ok(value)
}

async fn read<T: DeserializeOwned>(source: &Source, command: &ReadCommand) -> Result<T, SourceError> {
    let text = source.query(command).await?;
    serde_json::from_str(&text)
        .map_err(|_| SourceError::Unavailable("The node answered with something that is not JSON.".into()))
}

async fn ask_all(app: &App, command: &ReadCommand) -> Vec<Answer> {
    ask_all_for(app, command, Some).await
}

/// Only a part of each answer.
async fn ask_all_for<T: DeserializeOwned>(
    app: &App,
    command: &ReadCommand,
    part: fn(T) -> Option<Value>,
) -> Vec<Answer> {
    let mut sources: Vec<(String, Arc<Source>)> =
        app.sources.read().await.iter().map(|(id, s)| (id.clone(), Arc::clone(s))).collect();
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    join_all(sources.into_iter().map(|(node, source)| async move {
        match read(&source, command).await.map(part) {
            Ok(mut data) => {
                data.iter_mut().for_each(cleaned);
                Answer { node, ok: true, error: None, data }
            }
            Err(err) => Answer { node, ok: false, error: Some(err.to_string()), data: None },
        }
    }))
    .await
}
