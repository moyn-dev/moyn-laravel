use std::fmt;
use std::time::Duration;

use laravel::config::Env;
use laravel::config::mail::MailerConfig;

/// The name the transport is registered under, and the name of the mailer the provider adds.
pub const DRIVER: &str = "scaleway";

/// Where a mailer sends through Scaleway's Transactional Email: the key, the Project and the region.
///
/// | Field | Variable | Default |
/// | --- | --- | --- |
/// | `secret_key` | `SCALEWAY_SECRET_KEY` | none: the mailer can't send without it |
/// | `project_id` | `SCALEWAY_PROJECT_ID` | none: the mailer can't send without it |
/// | `region` | `SCALEWAY_REGION` | `fr-par`, the one region the service runs in |
///
/// ```
/// use laravel::config::mail::Mail;
/// use moyn_laravel_mail_scaleway::Scaleway;
///
/// let mut mail = Mail::default();
/// mail.add_mailer("marketing", Scaleway::new("secret", "project-uuid"));
/// ```
#[derive(Clone)]
pub struct Scaleway {
    /// The secret key of an API key with the right to send email in the Project. `Debug` never shows it.
    pub secret_key: String,
    /// The ID of the Project whose verified domains send the email.
    pub project_id: String,
    /// The region of the Project's domains.
    pub region: String,
    /// The API's origin: `https://api.scaleway.com`. Change it for a test server or a proxy.
    pub endpoint: String,
    /// How long one request may take: ten seconds.
    pub timeout: Duration,
}

impl Scaleway {
    /// Sends with this key in this Project, in `fr-par`.
    pub fn new(secret_key: impl Into<String>, project_id: impl Into<String>) -> Self {
        Self {
            secret_key: secret_key.into(),
            project_id: project_id.into(),
            region: "fr-par".into(),
            endpoint: "https://api.scaleway.com".into(),
            timeout: Duration::from_secs(10),
        }
    }

    /// Reads `SCALEWAY_SECRET_KEY`, `SCALEWAY_PROJECT_ID` and `SCALEWAY_REGION`, without the spaces around them. An
    /// unset key or Project leaves its field empty, and [`check`](Self::check) names it; an unset region keeps
    /// `fr-par`.
    pub fn from_env(env: &Env) -> Self {
        let read = |name: &str| env.get::<String>(name).map(|value| value.trim().to_owned());
        let mut settings = Self::new(
            read("SCALEWAY_SECRET_KEY").unwrap_or_default(),
            read("SCALEWAY_PROJECT_ID").unwrap_or_default(),
        );
        if let Some(region) = read("SCALEWAY_REGION") {
            settings.region = region;
        }

        settings
    }

    /// Sends in another region.
    #[must_use]
    pub fn region(mut self, region: impl Into<String>) -> Self {
        self.region = region.into();
        self
    }

    /// Sends requests to another origin, such as a test server or a proxy.
    #[must_use]
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = endpoint.into();
        self
    }

    /// Lets one request take this long.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Fails when a value the mailer needs is empty, naming the variable that sets it.
    ///
    /// # Errors
    ///
    /// Names the first empty value of the mailer `mailer`.
    pub fn check(&self, mailer: &str) -> laravel::Result<()> {
        for (value, variable, what) in [
            (&self.secret_key, "SCALEWAY_SECRET_KEY", "secret key"),
            (&self.project_id, "SCALEWAY_PROJECT_ID", "Project ID"),
            (&self.region, "SCALEWAY_REGION", "region"),
        ] {
            if value.is_empty() {
                return Err(laravel::Error::msg(format!(
                    "the Scaleway mailer `{mailer}` has no {what}; set `{variable}`"
                )));
            }
        }

        Ok(())
    }

    pub(crate) fn url(&self) -> String {
        format!(
            "{}/transactional-email/v1alpha1/regions/{}/emails",
            self.endpoint.trim_end_matches('/'),
            self.region
        )
    }
}

impl fmt::Debug for Scaleway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scaleway")
            .field("secret_key", &"[redacted]")
            .field("project_id", &self.project_id)
            .field("region", &self.region)
            .field("endpoint", &self.endpoint)
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl From<Scaleway> for MailerConfig {
    fn from(settings: Scaleway) -> Self {
        MailerConfig::custom(DRIVER).settings(settings).into()
    }
}
