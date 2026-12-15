//! One listener per server: `LISTEN live_events` on the process's shared connection (`moyn-laravel-listen`), woken
//! streams passed on to the sockets of this server.

use moyn_laravel_listen::{Heard, Listener};
use tokio::sync::broadcast;

/// The channel every server listens on; the payload is the stream's id.
pub(crate) const CHANNEL: &str = "live_events";

#[derive(Clone)]
pub(crate) struct Hub {
    woken: broadcast::Sender<i64>,
}

impl Hub {
    pub(crate) async fn start(listener: &Listener) -> Self {
        let (woken, _) = broadcast::channel(1024);
        tokio::spawn(pass_on(listener.listen(CHANNEL).await, woken.clone()));

        Self { woken }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<i64> {
        self.woken.subscribe()
    }
}

/// Passes each woken stream on. A lost connection or a lag costs a moment, never an event: sockets read the table
/// every few seconds anyway.
async fn pass_on(mut heard: broadcast::Receiver<Heard>, woken: broadcast::Sender<i64>) {
    loop {
        match heard.recv().await {
            Ok(Heard::Note(payload)) => {
                if let Ok(stream) = payload.parse() {
                    let _ = woken.send(stream);
                }
            }
            Ok(Heard::Lost) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}
