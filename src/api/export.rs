//! Things to keep or to paste elsewhere: events, reports, snippets, policies.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::charts::EventsQuery;
use super::{ApiError, App, fleet::source};
use crate::actions::kernel::{Kernel, look};
use crate::actions::plan::sentence;
use crate::model::ThreatEvent;
use crate::parse::rfc3339;
use crate::query;
use crate::source::text::{Hours, Site, TextCommand};
use crate::state::MAX_EVENTS;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Json,
    Csv,
    Markdown,
}

#[derive(Deserialize)]
pub struct FormatQuery {
    #[serde(default)]
    format: Format,
}

/// Every event in memory that matches, newest first.
pub async fn events(
    State(app): State<App>,
    Query(format): Query<FormatQuery>,
    Query(q): Query<EventsQuery>,
) -> Response {
    let mut events = query::events(&app.fleet, &q.filter(MAX_EVENTS)).events;
    // The list on screen leaves out what was allowed, too.
    events.retain(|e| e.verdict.is_threat());
    match format.format {
        Format::Csv => ([(CONTENT_TYPE, "text/csv; charset=utf-8")], csv(&events)).into_response(),
        _ => axum::Json(events).into_response(),
    }
}

fn csv(events: &[ThreatEvent]) -> String {
    let mut out = String::from("time,node,verdict,address,class,part,kind,path,offense,decoy\r\n");
    for e in events {
        let offense = e.offense.map(|n| n.to_string()).unwrap_or_default();
        let cells = [
            rfc3339(e.ts),
            e.node.to_string(),
            word(e.verdict),
            e.actor.to_string(),
            e.class.to_string(),
            word(e.layer),
            e.kind.to_string(),
            e.path.as_deref().unwrap_or_default().to_owned(),
            offense,
            e.canary.as_deref().unwrap_or_default().to_owned(),
        ];
        out.push_str(&cells.map(|c| cell(&c)).join(","));
        out.push_str("\r\n");
    }
    out
}

/// The same word the interface uses.
fn word(value: impl Serialize) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Attackers choose what is in a path. A spreadsheet would run a cell that starts like a formula.
/// Where a comma is the decimal sign it divides at `;` instead, so every part counts as a cell.
fn cell(text: &str) -> String {
    let safe = |part: &str| {
        let formula = part.trim_start_matches(['"', ' ']).starts_with(['=', '+', '-', '@', '\t', '\r']);
        if formula { format!("'{part}") } else { part.to_owned() }
    };
    let text = text.split(';').map(safe).collect::<Vec<_>>().join(";");
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text }
}

#[derive(Deserialize)]
pub struct ReportQuery {
    #[serde(default)]
    format: Format,
    hours: Hours,
}

pub async fn report(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, ApiError> {
    let json = matches!(q.format, Format::Json);
    let kind = if json { "application/json" } else { "text/markdown; charset=utf-8" };
    let text = text(&app, &id, TextCommand::Report { json, hours: q.hours }).await?;
    Ok(([(CONTENT_TYPE, kind)], text).into_response())
}

#[derive(Deserialize)]
pub struct BaitQuery {
    /// Without it, the plugin for WordPress.
    site: Option<Site>,
}

pub async fn bait(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<BaitQuery>,
) -> Result<String, ApiError> {
    text(&app, &id, q.site.map_or(TextCommand::WordPressPlugin, TextCommand::Bait)).await
}

#[derive(Deserialize)]
pub struct PolicyQuery {
    #[serde(default)]
    enforce: bool,
}

pub async fn kernel_policy(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<PolicyQuery>,
) -> Result<String, ApiError> {
    let source = source(&app, &id).await?;
    let Some(node) = source.remote() else {
        let why = "This is a demo. Connect a node to get a policy made for it.";
        return Err(ApiError(StatusCode::BAD_GATEWAY, why.into()));
    };
    let policy = node.kernel_policy(q.enforce).await;
    policy.map(|made| made.text).map_err(|why| ApiError(StatusCode::BAD_GATEWAY, sentence(why.text())))
}

/// What the kernel of a node watches for, and why it cannot.
pub async fn kernel(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Kernel>, ApiError> {
    let now = look(&*source(&app, &id).await?).await;
    now.map(Json).map_err(|why| ApiError(StatusCode::BAD_GATEWAY, why))
}

async fn text(app: &App, id: &str, command: TextCommand) -> Result<String, ApiError> {
    let text = source(app, id).await?.text(command).await;
    text.map_err(|why| ApiError(StatusCode::BAD_GATEWAY, why))
}

#[cfg(test)]
mod tests {
    use super::cell;

    #[test]
    fn a_cell_is_never_a_formula() {
        assert_eq!(cell("/a"), "/a");
        assert_eq!(cell("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!((cell("+1"), cell("-1"), cell("@a")), ("'+1".into(), "'-1".into(), "'@a".into()));
        assert_eq!(cell("a,\"b\""), "\"a,\"\"b\"\"\"");
    }

    /// Where a comma is the decimal sign, a spreadsheet divides at `;`, also inside our quotes.
    #[test]
    fn no_part_of_a_cell_is_a_formula_either() {
        assert_eq!(cell("/a;=1+1"), "/a;'=1+1");
        assert_eq!(cell("/a;b;@x"), "/a;b;'@x");
        assert_eq!(cell("/a;\"=1+1\""), "\"/a;'\"\"=1+1\"\"\"");
        assert_eq!(cell("/a; +1"), "/a;' +1");
        assert_eq!(cell("/a;v=1"), "/a;v=1");
    }
}
