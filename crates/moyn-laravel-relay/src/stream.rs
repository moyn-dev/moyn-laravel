//! `GET /relay`: one server-sent event stream per device, for every hint of its user.

use std::time::Duration;

use laravel::auth::{Authenticatable, Authenticated};
use laravel::http::sse::{Event, EventStream};
use laravel::prelude::*;
use serde_json::json;

use crate::hub::{Hub, user_key};

/// What the provider set.
pub(crate) struct Relay {
    pub(crate) renew_after: Duration,
}

/// Opens the stream of the session's user. A guest is refused as the framework refuses one.
///
/// The stream first sends `relay:open` with `{"renew_in": seconds}`, then each hint told to its user, named as told,
/// with the hint's ids as data. It ends after `renew_in`, so an open device signs in again; it ends early when this
/// process lost notes, and the device comes back and fetches. While the process does not listen, the stream is
/// refused with a `503`: it could miss a hint without ending. A comment goes out every 15 seconds on a quiet stream.
pub(crate) async fn stream<U: Authenticatable>(Authenticated(user): Authenticated<U>) -> laravel::Result<Response> {
    let relay = laravel::resolve::<Relay>().await?;
    let hub = laravel::resolve::<Hub>().await?;
    let mut subscription = hub.subscribe(user_key(&user.auth_id())?);
    // Subscribed first, then asked: a loss after this point ends the stream; one before it refuses the stream.
    if !hub.listening() {
        return Err(laravel::abort_with(
            503,
            "The relay is not listening now; try again shortly.",
        ));
    }
    let renew_after = relay.renew_after;
    Ok(EventStream::channel(async move |sse| {
        sse.send(Event::new(
            "relay:open",
            Json(json!({ "renew_in": renew_after.as_secs() })),
        ))
        .await?;
        let until = tokio::time::Instant::now() + renew_after;
        loop {
            let note = tokio::select! {
                note = subscription.notes.recv() => note,
                () = tokio::time::sleep_until(until) => return Ok(()),
            };
            let Some(note) = note else { return Ok(()) };
            sse.send(Event::new(note.event.clone(), Json(note.ids.clone()))).await?;
        }
    })
    .without_end_event()
    .with_header(http::header::CACHE_CONTROL, "no-store")
    .into_response())
}
