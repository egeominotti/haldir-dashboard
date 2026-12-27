//! The configuration of a node, as a file and as a list of settings.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, App, fleet::source};
use crate::actions::catalogue::{self, Setting};
use crate::actions::form::{self, Values};
use crate::actions::plan::sentence;
use crate::source::file::Digest;

#[derive(Serialize)]
pub struct ConfigText {
    base: Digest,
    #[serde(flatten)]
    now: Form,
}

/// The same configuration twice: what the file says and what it means.
#[derive(Serialize)]
pub struct Form {
    text: String,
    /// `None` when the text is not valid.
    values: Option<Values>,
    problem: Option<String>,
}

impl Form {
    fn of(text: String) -> Self {
        match form::values(&text) {
            Ok(values) => Self { text, values: Some(values), problem: None },
            Err(why) => Self { text, values: None, problem: Some(why) },
        }
    }
}

/// What every setting does, for the form.
pub async fn catalogue() -> Json<&'static [Setting]> {
    Json(catalogue::all())
}

/// Haldir keeps its keys elsewhere, but the file can hold private addresses: it is read only
/// when a person opens it.
pub async fn config(State(app): State<App>, Path(id): Path<String>) -> Result<Json<ConfigText>, ApiError> {
    let text = source(&app, &id).await?.read_config().await;
    let text = text.map_err(|why| ApiError(StatusCode::BAD_GATEWAY, sentence(why)))?;
    Ok(Json(ConfigText { base: Digest::of(&text), now: Form::of(text) }))
}

#[derive(Deserialize)]
pub struct EditBody {
    text: String,
    #[serde(default)]
    changes: Values,
}

/// Works on the text alone. No node is asked and nothing is saved.
pub async fn edit(Json(body): Json<EditBody>) -> Result<Json<Form>, ApiError> {
    if body.changes.is_empty() {
        return Ok(Json(Form::of(body.text)));
    }
    let text = form::set(&body.text, &body.changes);
    text.map(|text| Json(Form::of(text))).map_err(|why| ApiError(StatusCode::BAD_REQUEST, why))
}
