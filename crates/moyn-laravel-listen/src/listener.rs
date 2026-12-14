//! One `LISTEN` connection for the whole process, whatever the number of Postgres channels and of the crates that
//! listen on them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use laravel::config::Config;
use laravel::config::database::Source;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_postgres::AsyncMessage;

use crate::Dialer;

/// How long [`Listener::listen`] waits for its `LISTEN` to stand before it returns anyway.
const STANDS_WITHIN: Duration = Duration::from_secs(2);

/// How often a quiet connection is asked whether it is still there: a peer gone without a word is found within this
/// and [`PING_ANSWERED_WITHIN`].
const PING_EVERY: Duration = Duration::from_secs(30);
const PING_ANSWERED_WITHIN: Duration = Duration::from_secs(10);

/// How many notes wait for a slow receiver before it lags and is told so.
const BACKLOG: usize = 1024;

/// What a receiver of [`Listener::listen`] hears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A notification's payload.
    Note(Arc<str>),
    /// The connection was lost, and a note sent before it listens again is gone. A receiver that must not miss one
    /// reads what it needs again, or tells its own readers to.
    Lost,
}

/// The process's one listening connection, shared: each crate that needs `NOTIFY` asks it for a channel
/// ([`listen`](Self::listen)), and every channel rides the same connection. It dials again a second after a lost
/// connection and listens on every channel again; each receiver hears [`Heard::Lost`] meanwhile.
///
/// An application gets one through the container: a crate's provider calls [`register`](crate::register), and many
/// may, since the last binding of a type wins and each builds the same thing.
#[derive(Clone)]
pub struct Listener {
    channels: Channels,
    commands: mpsc::UnboundedSender<Command>,
    listening: watch::Receiver<bool>,
}

type Channels = Arc<Mutex<HashMap<String, broadcast::Sender<Heard>>>>;

/// A channel to listen on now, and whom to tell once the `LISTEN` stands.
struct Command {
    channel: String,
    stands: oneshot::Sender<()>,
}

impl Listener {
    /// A listener on the default database connection's URL, read as the framework reads it.
    ///
    /// # Errors
    ///
    /// The default connection has no URL, or a URL or `sslrootcert` the framework would refuse.
    pub fn start(config: &Config) -> laravel::Result<Self> {
        let connection = config
            .database
            .connections
            .get(&config.database.default)
            .ok_or_else(|| laravel::Error::msg("Listening needs the default database connection."))?;
        let Source::Url(url) = &connection.source else {
            return Err(laravel::Error::msg("Listening needs a database URL."));
        };
        let dialer = Dialer::new(url).map_err(|error| laravel::Error::msg(format!("Listening: {error}")))?;

        Ok(Self::new(dialer))
    }

    /// A listener that dials with `dialer`. It starts its connection at once, on the current Tokio runtime, and
    /// stops once every clone of it is dropped.
    #[must_use]
    pub fn new(dialer: Dialer) -> Self {
        let channels = Channels::default();
        let (commands, received) = mpsc::unbounded_channel();
        let (told, listening) = watch::channel(false);
        tokio::spawn(run(dialer, channels.clone(), received, told));

        Self {
            channels,
            commands,
            listening,
        }
    }

    /// Whether the connection listens now, on every channel asked for. It turns false before receivers hear
    /// [`Heard::Lost`], and true only once every `LISTEN` stands again: a receiver that starts while it is false may
    /// miss notes without hearing `Lost`, so it should not count on what it hears until this is true.
    #[must_use]
    pub fn is_listening(&self) -> bool {
        *self.listening.borrow()
    }

    /// What arrives on the Postgres channel `channel` from now on. Waits up to two seconds for the `LISTEN` to stand,
    /// so a note sent right after this returns is heard; while the database can't be reached it returns at that
    /// limit, and the receiver hears from the next connection on.
    ///
    /// A channel, once asked for, is listened on for the life of the process: they are a few fixed names.
    pub async fn listen(&self, channel: &str) -> broadcast::Receiver<Heard> {
        let receiver = self
            .channels
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(channel.to_owned())
            .or_insert_with(|| broadcast::channel(BACKLOG).0)
            .subscribe();
        let (stands, standing) = oneshot::channel();
        if self
            .commands
            .send(Command {
                channel: channel.to_owned(),
                stands,
            })
            .is_ok()
        {
            let _ = tokio::time::timeout(STANDS_WITHIN, standing).await;
        }

        receiver
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Listener").finish_non_exhaustive()
    }
}

fn listen_sql(channel: &str) -> String {
    format!("LISTEN \"{}\"", channel.replace('"', "\"\""))
}

fn known(channels: &Channels) -> Vec<String> {
    channels
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keys()
        .cloned()
        .collect()
}

fn tell(channels: &Channels, channel: &str, heard: Heard) {
    if let Some(sender) = channels.lock().unwrap_or_else(PoisonError::into_inner).get(channel) {
        let _ = sender.send(heard);
    }
}

/// What follows a connection's end.
enum Next {
    Redial,
    Stop,
}

/// `LISTEN` on every channel asked for so far; `false` when the connection refused one.
async fn listen_all(client: &tokio_postgres::Client, channels: &Channels) -> bool {
    for channel in known(channels) {
        if let Err(error) = client.batch_execute(&listen_sql(&channel)).await {
            tracing::warn!(%error, channel, "Can't listen.");
            return false;
        }
    }
    true
}

/// Hands out notes and takes new channels until the connection ends, or every [`Listener`] is dropped.
async fn serve(
    client: &tokio_postgres::Client,
    messages: &mut mpsc::UnboundedReceiver<AsyncMessage>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    channels: &Channels,
) -> Next {
    let mut ping = tokio::time::interval(PING_EVERY);
    ping.reset();
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(command) = command else { return Next::Stop };
                if let Err(error) = client.batch_execute(&listen_sql(&command.channel)).await {
                    tracing::warn!(%error, channel = command.channel, "Can't listen.");
                    return Next::Redial;
                }
                let _ = command.stands.send(());
            }
            message = messages.recv() => match message {
                Some(AsyncMessage::Notification(note)) => {
                    tell(channels, note.channel(), Heard::Note(note.payload().into()));
                }
                Some(_) => {}
                None => return Next::Redial,
            },
            _ = ping.tick() => {
                let answered = tokio::time::timeout(PING_ANSWERED_WITHIN, client.batch_execute("")).await;
                if !matches!(answered, Ok(Ok(()))) {
                    tracing::warn!("A listening connection to the database stopped answering.");
                    return Next::Redial;
                }
            }
        }
    }
}

/// Listens until every [`Listener`] is dropped, dialling again a second after a lost connection.
async fn run(
    dialer: Dialer,
    channels: Channels,
    mut commands: mpsc::UnboundedReceiver<Command>,
    listening: watch::Sender<bool>,
) {
    loop {
        match dialer.connect().await {
            Ok((client, mut messages)) => {
                if listen_all(&client, &channels).await {
                    let _ = listening.send(true);
                    if let Next::Stop = serve(&client, &mut messages, &mut commands, &channels).await {
                        return;
                    }
                }
                let _ = listening.send(false);
                for channel in known(&channels) {
                    tell(&channels, &channel, Heard::Lost);
                }
            }
            Err(error) => tracing::warn!(%error, "Can't reach the database to listen."),
        }
        if commands.is_closed() {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
