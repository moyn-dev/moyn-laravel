//! What the application does to a stream from the server: add an event inside its own transaction, give a browser a
//! ticket to read, ask who reads now, and clear a stream.

use laravel::crypt;
use laravel::db::{self, Json};
use laravel::model::{create, update};
use laravel::time::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hub::CHANNEL;
use crate::model::LivePresence;
use crate::{LiveEvent, LiveStream};

/// How long a ticket opens a socket for. A socket opened in time reads on for as long as it stays open.
pub const TICKET_LIFE: SignedDuration = SignedDuration::from_secs(30);
/// How long a socket not seen counts as here: three of its sweeps.
/// The longest holder, as `live_presences.holder` takes it.
const HOLDER_MAX: usize = 255;

pub(crate) const HERE_FOR: SignedDuration = SignedDuration::from_secs(15);

/// What a ticket holds, sealed under the application's key: one stream, who reads it, and until when.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Ticket {
    #[serde(rename = "s")]
    pub stream_id: i64,
    #[serde(rename = "a")]
    pub account_id: i64,
    #[serde(rename = "h")]
    pub holder: String,
    #[serde(rename = "e")]
    pub expires: i64,
}

/// Adds an event to the account's stream `name`, made on its first event, and gives its number. Call it inside the
/// transaction of the action whose change it tells: the event is stored with that change or not at all, and the
/// notify that wakes the readers is sent only when it commits.
///
/// # Errors
///
/// When the database can't be written.
pub async fn append(account_id: i64, name: &str, body: Value) -> laravel::Result<i64> {
    db::transaction(async |_| {
        let mut stream = stream_locked(account_id, name).await?;
        let seq = stream.last_seq + 1;
        update!(stream { last_seq: seq }).await?;
        create!(LiveEvent {
            account_id,
            live_stream_id: stream.id,
            seq,
            body: Json(body.clone()),
        })
        .await?;
        wake(stream.id).await?;

        Ok(seq)
    })
    .await
}

/// A ticket that opens reading sockets on the account's stream `name`, made if it has no event yet: as many as it is
/// shown for within [`TICKET_LIFE`], nothing after. It is kept nowhere, so it can't be taken back early. `holder` is how the others see this socket in who is here: the application's word for the reader, such
/// as `recorder` or `member:ada`. Hand it to the browser, which opens `GET /live?ticket=…`. Whoever holds a ticket may
/// read the stream: make one only for a caller the application let read it.
///
/// # Errors
///
/// When the database can't be written, or the application has no key.
pub async fn ticket(account_id: i64, name: &str, holder: &str) -> laravel::Result<String> {
    if holder.is_empty() || holder.chars().count() > HOLDER_MAX {
        return Err(laravel::abort_with(422, "A holder is 1 to 255 characters."));
    }
    let stream = db::transaction(async |_| stream_locked(account_id, name).await).await?;

    crypt::encrypt(Ticket {
        stream_id: stream.id,
        account_id,
        holder: holder.to_owned(),
        expires: (Timestamp::now() + TICKET_LIFE).as_second(),
    })
}

/// Who reads the account's stream `name` now, by holder, one entry a socket, in the order they came.
///
/// # Errors
///
/// When the database can't be read.
pub async fn present(account_id: i64, name: &str) -> laravel::Result<Vec<String>> {
    let Some(stream) = named(account_id, name).await? else {
        return Ok(Vec::new());
    };

    holders(stream.id).await
}

/// Removes the account's stream `name` with its events. A socket reading it is closed with `4410`; a later
/// [`append`] starts it again from 1.
///
/// # Errors
///
/// When the database can't be written.
pub async fn clear(account_id: i64, name: &str) -> laravel::Result<()> {
    db::transaction(async |_| {
        lock(account_id, name).await?;
        let Some(stream) = named(account_id, name).await? else {
            return Ok(());
        };
        let id = stream.id;
        stream.delete().await?;
        wake(id).await
    })
    .await
}

/// The holders of the sockets seen on a stream lately.
pub(crate) async fn holders(stream_id: i64) -> laravel::Result<Vec<String>> {
    Ok(LivePresence::query()
        .filter(LivePresence::live_stream_id.eq(stream_id) & LivePresence::seen_at.gt(Timestamp::now() - HERE_FOR))
        .order_by(LivePresence::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|presence| presence.holder)
        .collect())
}

/// Removes the presences of a stream not seen for `HERE_FOR`: those of a server that died with its sockets open.
pub(crate) async fn forget_gone(stream_id: i64) -> laravel::Result<()> {
    let gone = LivePresence::query()
        .filter(LivePresence::live_stream_id.eq(stream_id) & LivePresence::seen_at.le(Timestamp::now() - HERE_FOR))
        .get()
        .await?;
    for presence in gone {
        presence.delete().await?;
    }
    Ok(())
}

/// Wakes every server's readers of the stream once the transaction commits.
pub(crate) async fn wake(stream_id: i64) -> laravel::Result<()> {
    let payload = stream_id.to_string();
    db::query!("SELECT pg_notify({CHANNEL}, {payload})").statement().await?;

    Ok(())
}

async fn named(account_id: i64, name: &str) -> laravel::Result<Option<LiveStream>> {
    LiveStream::query()
        .filter(LiveStream::account_id.eq(account_id) & LiveStream::name.eq(name))
        .first()
        .await
}

/// The stream, made if missing, its row locked until the transaction ends: adds to one stream wait on each other.
async fn stream_locked(account_id: i64, name: &str) -> laravel::Result<LiveStream> {
    lock(account_id, name).await?;
    if named(account_id, name).await?.is_none() {
        create!(LiveStream { account_id, name }).await?;
    }

    LiveStream::query()
        .filter(LiveStream::account_id.eq(account_id) & LiveStream::name.eq(name))
        .lock_for_update()
        .first()
        .await?
        .ok_or_else(|| laravel::abort(404))
}

/// Holds the name until the transaction ends, so two servers that make the same stream at once make it once.
async fn lock(account_id: i64, name: &str) -> laravel::Result<()> {
    db::query!("SELECT pg_advisory_xact_lock(7101, hashtext({account_id}::text || '/' || {name}))")
        .statement()
        .await?;

    Ok(())
}
