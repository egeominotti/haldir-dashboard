use std::convert::Infallible;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::stream::{self, Stream};
use serde::Serialize;
use tokio::sync::broadcast::error::RecvError;

use super::App;
use crate::state::Update;

/// Sends a snapshot, then differences. A reader too slow to keep up gets a new snapshot
/// instead of silently missing events.
pub async fn stream(State(app): State<App>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    // Subscribe before the first snapshot, so nothing falls in between.
    let updates = app.fleet.subscribe();
    let body = stream::unfold((app, updates, true), |(app, mut updates, first)| async move {
        let event = if first {
            message("snapshot", &app.fleet.snapshot())
        } else {
            match updates.recv().await {
                Ok(Update::Nodes(nodes)) => message("nodes", &nodes),
                Ok(Update::Events(events)) => message("events", &events),
                Ok(Update::Reset) | Err(RecvError::Lagged(_)) => {
                    updates = updates.resubscribe();
                    message("snapshot", &app.fleet.snapshot())
                }
                Err(RecvError::Closed) => return None,
            }
        };
        Some((Ok(event), (app, updates, false)))
    });
    Sse::new(body).keep_alive(KeepAlive::default())
}

fn message<T: Serialize>(name: &str, value: &T) -> Event {
    Event::default().event(name).json_data(value).unwrap_or_else(|_| Event::default().comment("skipped"))
}
