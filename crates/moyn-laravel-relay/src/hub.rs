//! This process's half of the relay: `LISTEN live_relay` on the shared connection, each note handed to the streams of
//! the users it names.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use moyn_laravel_listen::{Heard, Listener};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};

/// The Postgres channel every process listens on.
pub(crate) const CHANNEL: &str = "live_relay";

/// How many hints wait for one stream before it is let go: its device comes back and fetches.
const BACKLOG: usize = 64;

/// One hint, for some users: its name and its ids. Never text.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Note {
    #[serde(rename = "u")]
    pub(crate) users: Vec<String>,
    #[serde(rename = "e")]
    pub(crate) event: String,
    #[serde(rename = "i")]
    pub(crate) ids: BTreeMap<String, u64>,
}

/// A user's key in the hub: their id as text, a string without its quotes.
pub(crate) fn user_key(id: &impl Serialize) -> laravel::Result<String> {
    Ok(match serde_json::to_value(id)? {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    })
}

/// The streams of this process, by their users.
#[derive(Clone)]
pub(crate) struct Hub {
    inner: Arc<Inner>,
    listener: Listener,
}

/// A stream of a user: its number, and where its hints go.
type Holder = (u64, mpsc::Sender<Arc<Note>>);

#[derive(Default)]
struct Inner {
    streams: Mutex<HashMap<String, Vec<Holder>>>,
    next: AtomicU64,
}

/// A stream's hints, for as long as it holds this. It ends (`recv` gives `None`) when the connection was lost or the
/// stream fell behind: hints are gone then, and the device must come back and fetch.
pub(crate) struct Subscription {
    pub(crate) notes: mpsc::Receiver<Arc<Note>>,
    id: u64,
    hub: Hub,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.hub.forget(self.id);
    }
}

impl Hub {
    pub(crate) async fn start(listener: &Listener) -> Self {
        let hub = Self {
            inner: Arc::default(),
            listener: listener.clone(),
        };
        tokio::spawn(hub.clone().pass_on(listener.listen(CHANNEL).await));
        hub
    }

    /// Whether this process hears every note now. A stream that subscribed while it did not may have missed one
    /// without ending, so it must not open.
    pub(crate) fn listening(&self) -> bool {
        self.listener.is_listening()
    }

    /// The user's hints from now on.
    pub(crate) fn subscribe(&self, user: String) -> Subscription {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let (sender, notes) = mpsc::channel(BACKLOG);
        self.inner
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(user)
            .or_default()
            .push((id, sender));
        Subscription {
            notes,
            id,
            hub: self.clone(),
        }
    }

    fn forget(&self, id: u64) {
        let mut streams = self.inner.streams.lock().unwrap_or_else(PoisonError::into_inner);
        streams.retain(|_, held| {
            held.retain(|(holder, _)| *holder != id);
            !held.is_empty()
        });
    }

    /// Every stream ends: its device comes back and fetches.
    fn let_all_go(&self) {
        self.inner
            .streams
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn hand_out(&self, note: Note) {
        let note = Arc::new(note);
        let behind: Vec<u64> = {
            let streams = self.inner.streams.lock().unwrap_or_else(PoisonError::into_inner);
            note.users
                .iter()
                .filter_map(|user| streams.get(user))
                .flatten()
                .filter(|(_, sender)| sender.try_send(note.clone()).is_err())
                .map(|(id, _)| *id)
                .collect()
        };
        // A stream that can't take a hint now has missed it: let it go, so its device fetches.
        for id in behind {
            self.forget(id);
        }
    }

    async fn pass_on(self, mut heard: broadcast::Receiver<Heard>) {
        loop {
            match heard.recv().await {
                Ok(Heard::Note(payload)) => match serde_json::from_str::<Note>(&payload) {
                    Ok(note) => self.hand_out(note),
                    Err(error) => tracing::warn!(%error, "The relay heard a note it can't read."),
                },
                // Notes were missed: every stream ends, and every device fetches.
                Ok(Heard::Lost) | Err(broadcast::error::RecvError::Lagged(_)) => self.let_all_go(),
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    }
}
