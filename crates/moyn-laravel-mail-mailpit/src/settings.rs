use std::fmt;
use std::time::Duration;

use laravel::config::Env;
use laravel::config::mail::MailerConfig;
use url::Url;

/// The name the transport is registered under, and the name of the mailer the provider adds.
pub const DRIVER: &str = "mailpit";

/// Where a mailer hands its email to Mailpit.
///
/// | Field | Variable | Default |
/// | --- | --- | --- |
/// | `url` | `MAILPIT_URL` | `http://127.0.0.1:8025`, Mailpit's own address for its web UI and API |
///
/// ```
/// use laravel::config::mail::Mail;
/// use moyn_laravel_mail_mailpit::Mailpit;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("inbox", Mailpit::new("http://mailpit:8025"));
/// ```
#[derive(Clone)]
pub struct Mailpit {
    /// Mailpit's address, the origin of its web UI and API, with its webroot if it has one
    /// (`http://mailpit:8025/mail`). A `user:password@` in it is sent as basic authentication, never in the address,
    /// and never shown: errors and `Debug` write it as `***`.
    pub url: String,
    /// How long one request may take: ten seconds.
    pub timeout: Duration,
}

impl Mailpit {
    /// The address Mailpit listens on when started with no options.
    pub const DEFAULT_URL: &str = "http://127.0.0.1:8025";

    /// Sends to the Mailpit at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            timeout: Duration::from_secs(10),
        }
    }

    /// Reads `MAILPIT_URL`, without the spaces around it; unset or empty, [`DEFAULT_URL`](Self::DEFAULT_URL).
    pub fn from_env(env: &Env) -> Self {
        let url = env
            .get::<String>("MAILPIT_URL")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());

        Self::new(url.unwrap_or_else(|| Self::DEFAULT_URL.to_owned()))
    }

    /// Lets one request take this long.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Fails when the address is not an `http` or `https` URL with a host and without a query or fragment, naming
    /// the variable that sets it.
    ///
    /// # Errors
    ///
    /// Says what is wrong with the address of the mailer `mailer`.
    pub fn check(&self, mailer: &str) -> laravel::Result<()> {
        self.target(mailer).map(drop)
    }

    /// Where the send API is, without credentials, and the credentials apart.
    pub(crate) fn target(&self, mailer: &str) -> laravel::Result<Target> {
        let refuse = |why: &str| {
            laravel::Error::msg(format!(
                "the Mailpit mailer `{mailer}` has no usable address: `{}` {why}; set `MAILPIT_URL` to an http or \
                 https URL such as `{}`",
                self.shown(),
                Self::DEFAULT_URL
            ))
        };
        let mut url = Url::parse(self.url.trim()).map_err(|error| refuse(&format!("is no URL ({error})")))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(refuse("is not http or https"));
        }
        if url.host_str().is_none_or(str::is_empty) {
            return Err(refuse("names no host"));
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(refuse("has a query or a fragment, which Mailpit's address never has"));
        }

        let credentials = (!url.username().is_empty() || url.password().is_some())
            .then(|| (url.username().to_owned(), url.password().unwrap_or_default().to_owned()));
        url.set_username("").ok();
        url.set_password(None).ok();
        let path = format!("{}/api/v1/send", url.path().trim_end_matches('/'));
        url.set_path(&path);

        Ok(Target {
            send: url.into(),
            credentials,
        })
    }

    /// The address with any `user:password@` written as `***@`, for errors and `Debug`.
    pub(crate) fn shown(&self) -> String {
        let Some((scheme, rest)) = self.url.split_once("://") else {
            return self.url.clone();
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        match rest[..end].rfind('@') {
            Some(at) => format!("{scheme}://***@{}", &rest[at + 1..]),
            None => self.url.clone(),
        }
    }
}

impl fmt::Debug for Mailpit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mailpit")
            .field("url", &self.shown())
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Where a transport sends: the send API's address, and the credentials `MAILPIT_URL` held, as written there.
pub(crate) struct Target {
    pub(crate) send: String,
    pub(crate) credentials: Option<(String, String)>,
}

impl From<Mailpit> for MailerConfig {
    fn from(settings: Mailpit) -> Self {
        MailerConfig::custom(DRIVER).settings(settings).into()
    }
}
