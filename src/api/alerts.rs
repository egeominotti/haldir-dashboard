//! Alerts, set from the page. They are the same ones `haldir-dashboard watch` sends.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, App, setup::nodes};
use crate::actions::plan::sentence;
use crate::watch::{self, Settings};

type Reply<T> = Result<Json<T>, ApiError>;

fn refused(why: String) -> ApiError {
    ApiError(StatusCode::CONFLICT, sentence(why))
}

pub async fn show(State(app): State<App>) -> Reply<Settings> {
    watch::settings(nodes(app)?.home()).map(Json).map_err(refused)
}

#[derive(Deserialize)]
pub struct ChangeBody {
    /// Missing: keep the present one. Empty: none.
    webhook: Option<String>,
    desktop: bool,
    /// Missing: as it is.
    attacks: Option<bool>,
}

pub async fn change(State(app): State<App>, Json(body): Json<ChangeBody>) -> Reply<Settings> {
    let nodes = nodes(app)?;
    nodes.set_alerts(body.webhook.as_deref(), body.desktop, body.attacks).await.map_err(refused)?;
    watch::settings(nodes.home()).map(Json).map_err(refused)
}

#[derive(Serialize)]
pub struct Tried {
    name: &'static str,
    problem: Option<String>,
}

pub async fn test(State(app): State<App>) -> Reply<Vec<Tried>> {
    let tried = watch::try_all(nodes(app)?.home()).await.map_err(refused)?;
    Ok(Json(tried.into_iter().map(|(name, problem)| Tried { name, problem }).collect()))
}

#[derive(Deserialize)]
pub struct ServiceBody {
    on: bool,
}

#[derive(Serialize)]
pub struct Said {
    text: String,
}

/// Installs or removes the background watch of this user.
pub async fn service(State(app): State<App>, Json(body): Json<ServiceBody>) -> Reply<Said> {
    let home = nodes(app)?.home().to_path_buf();
    let work = move || if body.on { watch::install(&home) } else { watch::service::uninstall(&home) };
    let done = tokio::task::spawn_blocking(work).await.map_err(|_| refused("it stopped halfway".into()))?;
    done.map(|text| Json(Said { text })).map_err(refused)
}
