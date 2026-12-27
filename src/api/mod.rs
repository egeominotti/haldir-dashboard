//! HTTP interface used by the browser.

mod actions;
mod alerts;
mod charts;
mod export;
mod fleet;
mod settings;
mod setup;
mod stream;

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderName, SET_COOKIE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;

use crate::actions::engine::Engine;
use crate::assets;
use crate::nodes::Nodes;
use crate::session::{self, Session};
use crate::source::{Source, SourceError};
use crate::state::Fleet;

pub type Sources = RwLock<HashMap<String, Arc<Source>>>;

#[derive(Clone)]
pub struct App {
    pub fleet: Fleet,
    pub session: Arc<Session>,
    pub sources: Arc<Sources>,
    pub engine: Arc<Engine>,
    /// `None` in a demo.
    pub nodes: Option<Arc<Nodes>>,
}

/// A status and a sentence the reader can act on.
pub struct ApiError(pub StatusCode, pub String);

impl ApiError {
    pub fn invalid(text: &str) -> Self {
        Self(StatusCode::BAD_REQUEST, text.into())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<SourceError> for ApiError {
    fn from(err: SourceError) -> Self {
        let status = match err {
            SourceError::Invalid(_) => StatusCode::BAD_REQUEST,
            SourceError::Unavailable(_) => StatusCode::BAD_GATEWAY,
        };
        Self(status, err.to_string())
    }
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/api/session", post(open_session))
        .route("/api/stream", get(stream::stream))
        .route("/api/events", get(charts::events))
        .route("/api/events/export", get(export::events))
        .route("/api/series", get(charts::series))
        .route("/api/flow", get(charts::flow))
        .route("/api/attackers", get(charts::attackers))
        .route("/api/actors", get(charts::actor))
        .route("/api/bans", get(fleet::bans))
        .route("/api/trapped", get(fleet::trapped))
        .route("/api/canaries", get(fleet::canaries))
        .route("/api/mesh", get(fleet::mesh))
        .route("/api/mesh/start", get(fleet::mesh_start))
        .route("/api/campaigns", get(fleet::campaigns))
        .route("/api/address", get(actions::address))
        .route("/api/activity", get(actions::activity))
        .route("/api/alerts", get(alerts::show).put(alerts::change))
        .route("/api/alerts/test", post(alerts::test))
        .route("/api/alerts/service", post(alerts::service))
        .route("/api/actions/prepare", post(actions::prepare))
        .route("/api/actions/run", post(actions::run))
        .route("/api/config/edit", post(settings::edit))
        .route("/api/settings", get(settings::catalogue))
        .route("/api/nodes/{id}/config", get(settings::config))
        .route("/api/nodes/{id}/report", get(export::report))
        .route("/api/nodes/{id}/bait", get(export::bait))
        .route("/api/nodes/{id}/kernel", get(export::kernel))
        .route("/api/nodes/{id}/kernel-policy", get(export::kernel_policy))
        .route("/api/nodes/{id}/deliveries", get(fleet::deliveries))
        .route("/api/nodes/{id}/connect", post(setup::connect))
        .route("/api/nodes/{id}/doctor", get(fleet::doctor))
        .route("/api/nodes/{id}/check", post(fleet::check))
        .route("/api/setup/hosts", get(setup::hosts))
        .route("/api/setup/probe", post(setup::probe))
        .route("/api/setup/nodes", post(setup::add).put(setup::update))
        .route("/api/setup/nodes/{id}", delete(setup::remove))
        .fallback(assets::serve)
        // A configuration can hold long lists.
        .layer(DefaultBodyLimit::max(8 << 20))
        .layer(middleware::from_fn_with_state(app.clone(), session::guard))
        .layer(middleware::from_fn(plain_refusals))
        .layer(middleware::from_fn(security_headers))
        .with_state(app)
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn open_session(State(app): State<App>, Json(body): Json<Code>) -> Result<Response, ApiError> {
    let pass = app.session.redeem(&body.code).ok_or_else(|| {
        ApiError(
            StatusCode::FORBIDDEN,
            "This link was already used. Take the new one from the terminal.".into(),
        )
    })?;
    crate::say(&format!("Connected. To open another browser use {}", app.session.link()));
    Ok(([(SET_COOKIE, pass.cookie)], Json(json!({ "token": pass.token }))).into_response())
}

/// Refusals written by the web framework become what the page expects from every refusal.
async fn plain_refusals(request: Request, next: Next) -> Response {
    let is_api = request.uri().path().starts_with("/api/");
    let response = next.run(request).await;
    let is_text = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind.to_str().is_ok_and(|kind| kind.starts_with("text/plain")));
    if !is_api || !response.status().is_client_error() || !is_text {
        return response;
    }
    let status = response.status();
    let said = axum::body::to_bytes(response.into_body(), 4096).await.unwrap_or_default();
    ApiError(status, crate::parse::clean(&String::from_utf8_lossy(&said), 300)).into_response()
}

async fn security_headers(request: Request, next: Next) -> Response {
    const HEADERS: [(&str, &str); 5] = [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' data:; \
             connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
    ];
    let is_api = request.uri().path().starts_with("/api/");
    let mut response = next.run(request).await;
    if is_api {
        response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    for (name, value) in HEADERS {
        response.headers_mut().insert(HeaderName::from_static(name), HeaderValue::from_static(value));
    }
    response
}
