//! The reading socket: `GET /live?ticket=…`.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use laravel::crypt;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use tokio::sync::{broadcast, oneshot};

use crate::feed::{self, Ticket};
use crate::frames::{BAD_HELLO, CLEARED, Down, UNKNOWN_VERSION, Up, VERSION};
use crate::hub::Hub;
use crate::model::LivePresence;
use crate::{LiveEvent, LiveStream};

/// How many events a reader is sent per read of the table.
const BATCH: u64 = 100;
/// The largest frame a client may send.
const LARGEST_FRAME: usize = 1 << 16;
/// How long a frame may take to reach a client before its socket is dropped.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// How often a reader reads the table without being woken, in case a notify was lost, and says it is still here.
const SWEEP: Duration = Duration::from_secs(5);

type Sink = SplitSink<WebSocket, Message>;

/// The ticket in the query, as the application made it with [`crate::ticket`].
#[laravel::query]
pub struct TicketQuery {
    pub ticket: String,
}

/// `GET /live?ticket=…`: a reader's socket on the stream its ticket names. The ticket is the sign-in, so the route
/// needs no guard, and a browser, which can set no header on a socket, can use it. A refusal comes before the upgrade:
/// `403` for a ticket that is forged or past its time, `404` for a stream cleared since.
pub async fn read(ws: WebSocketUpgrade, Query(query): Query<TicketQuery>) -> laravel::Result<Response> {
    let ticket: Ticket = crypt::decrypt(&query.ticket).map_err(|_| laravel::abort(403))?;
    if ticket.expires < Timestamp::now().as_second() {
        return Err(laravel::abort(403));
    }
    let stream = LiveStream::query()
        .filter(LiveStream::id.eq(ticket.stream_id) & LiveStream::account_id.eq(ticket.account_id))
        .first()
        .await?
        .ok_or_else(|| laravel::abort(404))?;
    let hub = laravel::resolve::<Hub>().await?;
    let woken = hub.subscribe();

    let (socket_tx, socket_rx) = oneshot::channel();
    // The upgrade's own task has no application context, so the socket runs in one that has...
    laravel::task::background(async move {
        match socket_rx.await {
            Ok(socket) => reader(socket, stream, ticket.holder, woken).await,
            Err(_) => Ok(()),
        }
    })?;

    Ok(Response::new(ws.max_message_size(LARGEST_FRAME).on_upgrade(
        move |socket| async move {
            let _ = socket_tx.send(socket);
        },
    )))
}

async fn reader(
    socket: WebSocket,
    stream: LiveStream,
    holder: String,
    woken: broadcast::Receiver<i64>,
) -> laravel::Result<()> {
    let (mut sink, mut source) = socket.split();
    let Some(Up::Hello { v, after }) = next_frame(&mut source).await else {
        return close(&mut sink, BAD_HELLO, "say hello with the last number you hold").await;
    };
    if v != VERSION {
        return close(&mut sink, UNKNOWN_VERSION, "this server speaks version 2").await;
    }
    let after = after.unwrap_or(0).max(0);
    let Some(newest) = LiveStream::query().find(stream.id).await? else {
        return close(&mut sink, CLEARED, "the stream was cleared").await;
    };
    if after > newest.last_seq {
        return close(&mut sink, BAD_HELLO, "after is beyond the stream's newest event").await;
    }

    let made = create!(LivePresence {
        account_id: stream.account_id,
        live_stream_id: stream.id,
        socket: laravel::str::uuid().to_string(),
        holder,
        seen_at: Timestamp::now(),
    })
    .await;
    let presence = match made {
        Ok(presence) => presence,
        // Cleared a moment ago: its row is gone, and with it the key the presence names...
        Err(_) if LiveStream::query().find(stream.id).await?.is_none() => {
            return close(&mut sink, CLEARED, "the stream was cleared").await;
        }
        Err(error) => return Err(error),
    };
    let served = match feed::wake(stream.id).await {
        Ok(()) => serve(&mut sink, &mut source, &stream, after, presence.id, woken).await,
        Err(error) => Err(error),
    };
    let left = leave(presence.id, stream.id).await;
    if let Ok(Ended::Cleared) = served {
        close(&mut sink, CLEARED, "the stream was cleared").await?;
    }

    served.and(left)
}

enum Ended {
    Left,
    Cleared,
}

async fn serve(
    sink: &mut Sink,
    source: &mut futures_util::stream::SplitStream<WebSocket>,
    stream: &LiveStream,
    after: i64,
    presence_id: i64,
    mut woken: broadcast::Receiver<i64>,
) -> laravel::Result<Ended> {
    send(
        sink,
        &Down::Welcome {
            v: VERSION,
            stream: stream.name.clone(),
        },
    )
    .await?;
    let mut last = send_after(sink, stream, after).await?;
    send(sink, &Down::Replayed { seq: last }).await?;
    // A long replay may outlast the presence's time: it is seen now.
    seen(presence_id).await?;
    let mut here = Vec::new();

    // A socket dropped without a word (a sleeping laptop, a lost network) sends nothing and is never closed: each
    // sweep pings it, a browser answers by itself, and one silent past `HERE_FOR` is taken for gone.
    let silent_for = Duration::from_secs(feed::HERE_FOR.as_secs().unsigned_abs());
    let mut heard = tokio::time::Instant::now();
    let mut sweep = tokio::time::interval(SWEEP);
    loop {
        let wake = tokio::select! {
            wake = woken.recv() => match wake {
                Ok(id) => id == stream.id,
                Err(broadcast::error::RecvError::Lagged(_)) => true,
                Err(broadcast::error::RecvError::Closed) => return Ok(Ended::Left),
            },
            _ = sweep.tick() => {
                if heard.elapsed() > silent_for {
                    return Ok(Ended::Left);
                }
                send_ping(sink).await?;
                seen(presence_id).await?;
                feed::forget_gone(stream.id).await?;
                true
            },
            message = source.next() => match message {
                Some(Ok(message)) => {
                    heard = tokio::time::Instant::now();
                    match frame(&message) {
                        Some(Up::Ping) => send(sink, &Down::Pong).await?,
                        None if matches!(message, Message::Close(_)) => return Ok(Ended::Left),
                        _ => {}
                    }
                    false
                }
                _ => return Ok(Ended::Left),
            },
        };
        if !wake {
            continue;
        }
        if LiveStream::query().find(stream.id).await?.is_none() {
            return Ok(Ended::Cleared);
        }
        last = send_after(sink, stream, last).await?;
        let now = feed::holders(stream.id).await?;
        if now != here {
            send(sink, &Down::Here { holders: now.clone() }).await?;
            here = now;
        }
    }
}

/// The socket was heard of lately.
async fn seen(presence_id: i64) -> laravel::Result<()> {
    if let Some(mut presence) = LivePresence::query().find(presence_id).await? {
        update!(presence {
            seen_at: Timestamp::now()
        })
        .await?;
    }
    Ok(())
}

async fn send_ping(sink: &mut Sink) -> laravel::Result<()> {
    match tokio::time::timeout(SEND_TIMEOUT, sink.send(Message::Ping(Vec::new().into()))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(laravel::Error::msg(format!("The socket closed: {error}"))),
        Err(_) => Err(laravel::Error::msg(
            "The client took too long to read; its socket is dropped.",
        )),
    }
}

/// The socket is gone: its presence too, told to the others.
async fn leave(presence_id: i64, stream_id: i64) -> laravel::Result<()> {
    if let Some(presence) = LivePresence::query().find(presence_id).await? {
        presence.delete().await?;
    }
    feed::wake(stream_id).await
}

/// Sends every event of the stream after `last`, in order; returns the last number sent.
async fn send_after(sink: &mut Sink, stream: &LiveStream, mut last: i64) -> laravel::Result<i64> {
    loop {
        let events = LiveEvent::query()
            .filter(LiveEvent::live_stream_id.eq(stream.id))
            .filter(LiveEvent::seq.gt(last))
            .order_by(LiveEvent::seq.asc())
            .limit(BATCH)
            .get()
            .await?;
        let count = events.len() as u64;
        for event in events {
            last = event.seq;
            send(
                sink,
                &Down::Event {
                    seq: event.seq,
                    body: event.body.0,
                },
            )
            .await?;
        }
        if count < BATCH {
            return Ok(last);
        }
    }
}

async fn next_frame(source: &mut futures_util::stream::SplitStream<WebSocket>) -> Option<Up> {
    let message = tokio::time::timeout(Duration::from_secs(10), source.next())
        .await
        .ok()??
        .ok()?;
    frame(&message)
}

fn frame(message: &Message) -> Option<Up> {
    match message {
        Message::Text(text) => serde_json::from_str(text.as_str()).ok(),
        _ => None,
    }
}

async fn send(sink: &mut Sink, frame: &Down) -> laravel::Result<()> {
    let text = serde_json::to_string(frame)?;
    match tokio::time::timeout(SEND_TIMEOUT, sink.send(Message::Text(text.into()))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(laravel::Error::msg(format!("The socket closed: {error}"))),
        Err(_) => Err(laravel::Error::msg(
            "The client took too long to read; its socket is dropped.",
        )),
    }
}

async fn close(sink: &mut Sink, code: u16, reason: &str) -> laravel::Result<()> {
    let _ = sink
        .send(Message::Close(Some(CloseFrame {
            code,
            reason: reason.to_owned().into(),
        })))
        .await;
    Ok(())
}
