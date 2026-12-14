//! A connection to Postgres of its own, outside the app's pool, that listens: a pooled one goes back after each query,
//! and with it the `LISTEN`. The [`Listener`](crate::Listener) listens through it, and so may an application
//! ([`Dialer::listen`]). It reads `DATABASE_URL` as the framework does, so a URL the pool takes, this takes: the same
//! keys, and `sslmode` as libpq means it. `prefer` and `require` encrypt without checking the server's certificate;
//! `verify-ca` and `verify-full` check it against `sslrootcert`, or else the web's roots and the system's, and both
//! check the host name too.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use futures_util::StreamExt;
use laravel::config::database::SslMode;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use tokio::sync::mpsc;
use tokio_postgres::{AsyncMessage, Client, NoTls};
use tokio_postgres_rustls::MakeRustlsConnect;

/// The `application_name` a listening connection gives unless its URL names another.
pub const LISTENER_NAME: &str = "moyn-laravel-listen";

/// What to dial, read from the URL once: a bad URL or `sslrootcert` fails the start, not every dial.
pub struct Dialer {
    config: tokio_postgres::Config,
    tls: Option<MakeRustlsConnect>,
}

impl Dialer {
    /// Reads `url` as the framework reads `DATABASE_URL`.
    ///
    /// # Errors
    ///
    /// A URL the framework would refuse, or an `sslrootcert` that can't be read.
    pub fn new(url: &str) -> Result<Self, String> {
        let (config, mode, root_cert) = parse(url)?;
        let tls = if mode == SslMode::Disable {
            None
        } else {
            Some(MakeRustlsConnect::new(tls(mode, root_cert.as_deref())?))
        };

        Ok(Self { config, tls })
    }

    /// A connection of its own that listens on `channel`: the payloads of its notifications, until the connection
    /// ends or the receiver is dropped. Dial again then; a notify sent meanwhile is lost.
    ///
    /// # Errors
    ///
    /// The database can't be reached, or refuses the `LISTEN`.
    pub async fn listen(&self, channel: &str) -> Result<mpsc::UnboundedReceiver<String>, String> {
        let (client, mut messages) = self.connect().await?;
        client
            .batch_execute(&format!("LISTEN \"{}\"", channel.replace('"', "\"\"")))
            .await
            .map_err(|error| error.to_string())?;
        let (passed, payloads) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            // The client keeps the connection open while its notifications are passed on.
            let _client = client;
            while let Some(message) = messages.recv().await {
                if let AsyncMessage::Notification(notification) = message
                    && passed.send(notification.payload().to_owned()).is_err()
                {
                    return;
                }
            }
        });

        Ok(payloads)
    }

    /// A connection and the messages it gets; they stop when the connection ends.
    pub(crate) async fn connect(&self) -> Result<(Client, mpsc::UnboundedReceiver<AsyncMessage>), String> {
        let (passed, messages) = mpsc::unbounded_channel();
        let client = if let Some(tls) = &self.tls {
            let (client, connection) = self
                .config
                .connect(tls.clone())
                .await
                .map_err(|error| error.to_string())?;
            tokio::spawn(drive(connection, passed));
            client
        } else {
            let (client, connection) = self.config.connect(NoTls).await.map_err(|error| error.to_string())?;
            tokio::spawn(drive(connection, passed));
            client
        };

        Ok((client, messages))
    }
}

/// A connection runs only while its messages are polled: this polls them and passes them on, until it ends.
async fn drive<S, T>(mut connection: tokio_postgres::Connection<S, T>, passed: mpsc::UnboundedSender<AsyncMessage>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut polled = futures_util::stream::poll_fn(move |cx| connection.poll_message(cx));
    while let Some(message) = polled.next().await {
        match message {
            Ok(message) => {
                if passed.send(message).is_err() {
                    return;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "A listening connection to the database was lost.");
                return;
            }
        }
    }
}

/// `DATABASE_URL` as the framework reads it: the keys it knows, the rest left alone.
fn parse(raw: &str) -> Result<(tokio_postgres::Config, SslMode, Option<String>), String> {
    let url = url::Url::parse(raw).map_err(|error| format!("invalid database URL: {error}"))?;
    let decoded = |value: &str| {
        percent_encoding::percent_decode_str(value)
            .decode_utf8_lossy()
            .into_owned()
    };
    let mut config = tokio_postgres::Config::new();
    // So the connection shows in `pg_stat_activity` for what it is, unless the URL names it.
    config.application_name(LISTENER_NAME);
    let mut host = url.host_str().filter(|host| !host.is_empty()).map_or_else(
        || "localhost".to_owned(),
        |host| host.trim_matches(['[', ']']).to_owned(),
    );
    let mut port = url.port().unwrap_or(5432);
    config.user(if url.username().is_empty() {
        "postgres".to_owned()
    } else {
        decoded(url.username())
    });
    if let Some(password) = url.password() {
        config.password(decoded(password));
    }
    let database = url.path().trim_start_matches('/');
    if !database.is_empty() {
        config.dbname(decoded(database));
    }
    let mut mode = SslMode::Prefer;
    let mut root_cert = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "host" if !value.is_empty() => host = value.into_owned(),
            "port" => {
                port = value
                    .parse()
                    .map_err(|_| format!("invalid PostgreSQL port `{value}`"))?
            }
            "user" => {
                config.user(value.into_owned());
            }
            "password" => {
                config.password(value.into_owned());
            }
            "dbname" => {
                config.dbname(value.into_owned());
            }
            "sslmode" | "ssl-mode" => mode = value.parse().map_err(|error| format!("{error}"))?,
            "sslrootcert" => root_cert = Some(value.into_owned()),
            "sslcert" | "sslkey" => {
                return Err("A listening connection does not present a client certificate.".to_owned());
            }
            "application_name" => {
                config.application_name(value.into_owned());
            }
            "options" => {
                config.options(value.into_owned());
            }
            _ => {}
        }
    }
    if host.starts_with('/') {
        config.host_path(&host);
    } else {
        config.host(&host);
    }
    config.port(port);
    config.ssl_mode(match mode {
        SslMode::Disable => tokio_postgres::config::SslMode::Disable,
        SslMode::Prefer => tokio_postgres::config::SslMode::Prefer,
        _ => tokio_postgres::config::SslMode::Require,
    });

    Ok((config, mode, root_cert))
}

fn tls(mode: SslMode, root_cert: Option<&str>) -> Result<ClientConfig, String> {
    // The provider the framework installs for its own TLS, ring, unless one is in place; `ClientConfig::builder`
    // panics without one.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        #[expect(
            deprecated,
            reason = "ring as the framework has it; its post-quantum successor is aws-lc's C build"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let builder = ClientConfig::builder();
    let config = if matches!(mode, SslMode::VerifyCa | SslMode::VerifyFull) {
        builder.with_root_certificates(roots(root_cert)?)
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Unchecked))
    };

    Ok(config.with_no_client_auth())
}

/// The roots a certificate is checked against: `sslrootcert`'s, or the web's and the system's, loaded once.
fn roots(root_cert: Option<&str>) -> Result<RootCertStore, String> {
    if let Some(path) = root_cert {
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_file_iter(Path::new(path)).map_err(|error| format!("{path}: {error}"))? {
            roots
                .add(cert.map_err(|error| format!("{path}: {error}"))?)
                .map_err(|error| format!("{path}: {error}"))?;
        }
        return Ok(roots);
    }
    static DEFAULT: OnceLock<RootCertStore> = OnceLock::new();
    Ok(DEFAULT
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            for cert in rustls_native_certs::load_native_certs().certs {
                let _ = roots.add(cert);
            }
            roots
        })
        .clone())
}

/// `prefer` and `require`: encrypted, the certificate taken as it comes, as libpq and the framework do.
#[derive(Debug)]
struct Unchecked;

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::CryptoProvider::get_default()
            .map(|provider| provider.signature_verification_algorithms.supported_schemes())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_framework_s_keys_pass_and_its_own_are_left_alone() {
        let (config, mode, root_cert) = parse(
            "postgres://app:s%40c+ret@db.internal:6432/shop_next?sslmode=verify-full&sslrootcert=/ca.pem\
             &statement_cache_capacity=0&application_name=web",
        )
        .unwrap();
        assert_eq!(mode, SslMode::VerifyFull);
        assert_eq!(root_cert.as_deref(), Some("/ca.pem"));
        assert_eq!(config.get_user(), Some("app"));
        assert_eq!(config.get_password(), Some(&b"s@c+ret"[..]));
        assert_eq!(config.get_dbname(), Some("shop_next"));
        assert_eq!(config.get_ports(), &[6432]);
        assert_eq!(config.get_application_name(), Some("web"));
        assert_eq!(config.get_ssl_mode(), tokio_postgres::config::SslMode::Require);
    }

    #[test]
    fn without_sslmode_it_prefers_tls_as_libpq_does() {
        let (config, mode, _) = parse("postgres://postgres@127.0.0.1/app").unwrap();
        assert_eq!(mode, SslMode::Prefer);
        assert_eq!(config.get_application_name(), Some(LISTENER_NAME));
        assert_eq!(config.get_ssl_mode(), tokio_postgres::config::SslMode::Prefer);
    }

    #[test]
    fn a_client_certificate_is_refused_by_name() {
        assert!(parse("postgres://h/app?sslcert=/c.pem").is_err());
    }
}
