//! Telling users' devices that something of theirs changed.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::hub::{CHANNEL, Note, user_key};

/// The most a note may weigh: Postgres refuses a `NOTIFY` payload of 8000 bytes or more. A hint for more users than
/// fit goes out as several notes.
pub const HEAVIEST_NOTE: usize = 7900;

/// Tells `users` a hint: its `event`, a name such as `chat.changed`, and `ids`, numbers only, such as
/// `[("conversation", 12), ("seq", 41)]`. Never text: the device fetches what changed, under its user's rights.
///
/// The note goes out on the caller's own connection. Inside `db::transaction` Postgres sends it at commit, and drops it
/// on rollback; outside one it goes at once. A user's every open stream, on every process, gets it.
///
/// # Errors
///
/// When a user's id does not serialize, a single user's note would be too heavy for Postgres, or the query fails.
pub async fn tell<U: Serialize>(
    users: impl IntoIterator<Item = U>,
    event: &str,
    ids: &[(&str, u64)],
) -> laravel::Result<()> {
    let ids: BTreeMap<String, u64> = ids.iter().map(|(key, id)| ((*key).to_owned(), *id)).collect();
    let mut keys = Vec::new();
    for user in users {
        keys.push(user_key(&user)?);
    }
    keys.sort_unstable();
    keys.dedup();
    let mut notes = Vec::new();
    let mut batch: Vec<String> = Vec::new();
    for key in keys {
        batch.push(key);
        if weight(&batch, event, &ids)? > HEAVIEST_NOTE {
            let last = batch.pop().expect("one was just pushed");
            if batch.is_empty() {
                return Err(laravel::Error::msg(
                    "A hint for one user is too heavy for a Postgres note.",
                ));
            }
            notes.push(note(std::mem::take(&mut batch), event, &ids)?);
            batch.push(last);
        }
    }
    if !batch.is_empty() {
        notes.push(note(batch, event, &ids)?);
    }
    for note in notes {
        laravel::db::query!("SELECT pg_notify({CHANNEL}, {note})")
            .select()
            .await?;
    }
    Ok(())
}

fn weight(users: &[String], event: &str, ids: &BTreeMap<String, u64>) -> laravel::Result<usize> {
    Ok(note(users.to_vec(), event, ids)?.len())
}

fn note(users: Vec<String>, event: &str, ids: &BTreeMap<String, u64>) -> laravel::Result<String> {
    Ok(serde_json::to_string(&Note {
        users,
        event: event.to_owned(),
        ids: ids.clone(),
    })?)
}
