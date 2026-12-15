//! The stored streams, their events, and the sockets reading them now.

use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;
use serde_json::Value;

/// A named stream of an account; its events are numbered from 1, `last_seq` the newest.
#[model]
pub struct LiveStream {
    pub id: i64,
    pub account_id: i64,
    pub name: String,
    #[default]
    pub last_seq: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// One event of a stream, kept until the stream is cleared.
#[model]
pub struct LiveEvent {
    pub id: i64,
    pub account_id: i64,
    pub live_stream_id: i64,
    pub seq: i64,
    pub body: Json<Value>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A socket that reads a stream now, by the holder its ticket named. Never numbered nor replayed: a row lives while
/// its socket does, and one not seen for a while counts as gone.
#[model]
pub(crate) struct LivePresence {
    pub id: i64,
    pub account_id: i64,
    pub live_stream_id: i64,
    pub socket: String,
    pub holder: String,
    pub seen_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
