use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, Sse};
use futures_util::stream::{self, Stream};
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::timeout;

use super::App;
use crate::model::now_ms;
use crate::state::Update;

/// A page that hears nothing for longer than a few of these says that it lost this process.
const BEAT: Duration = Duration::from_secs(5);

/// Sends a snapshot, then differences. A reader too slow to keep up gets a new snapshot
/// instead of silently missing events.
pub async fn stream(State(app): State<App>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Subscribe before the first snapshot, so nothing falls in between.
    let updates = app.fleet.subscribe();
    let body = stream::unfold((app, updates, true), |(app, mut updates, first)| async move {
        let event = if first {
            message("snapshot", &app.fleet.snapshot())
        } else {
            match timeout(BEAT, updates.recv()).await {
                Err(_) => message("beat", &now_ms()),
                Ok(Ok(Update::Nodes(nodes))) => message("nodes", &nodes),
                Ok(Ok(Update::Events(events))) => message("events", &events),
                Ok(Ok(Update::Reset) | Err(RecvError::Lagged(_))) => {
                    updates = updates.resubscribe();
                    message("snapshot", &app.fleet.snapshot())
                }
                Ok(Err(RecvError::Closed)) => return None,
            }
        };
        Some((Ok(event), (app, updates, false)))
    });
    Sse::new(body)
}

fn message<T: Serialize>(name: &str, value: &T) -> Event {
    Event::default().event(name).json_data(value).unwrap_or_else(|_| Event::default().comment("skipped"))
}
