//! The frames, text frames of one JSON object each.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The version of the protocol this crate speaks.
pub const VERSION: u32 = 2;

/// A bad first frame.
pub(crate) const BAD_HELLO: u16 = 4400;
/// The stream was cleared while the socket read it.
pub(crate) const CLEARED: u16 = 4410;
/// A version the server does not speak.
pub(crate) const UNKNOWN_VERSION: u16 = 4426;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Up {
    Hello {
        v: u32,
        /// The last number the reader holds, 0 for none.
        after: Option<i64>,
    },
    Ping,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Down {
    Welcome {
        v: u32,
        stream: String,
    },
    Event {
        seq: i64,
        body: Value,
    },
    /// Every event after the reader's number is sent; what follows comes as it is added.
    Replayed {
        seq: i64,
    },
    /// Who reads the stream now, by holder, one entry a socket, this one among them.
    Here {
        holders: Vec<String>,
    },
    Pong,
}
