use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::ErrorContext as _;
use laravel::http::client::Client;
use laravel::mail::{Address, Email, SentMessage, Transport};
use serde::{Deserialize, Serialize};

use crate::Mailpit;
use crate::error::Rejection;
use crate::settings::Target;

/// Hands email to Mailpit with its `POST /api/v1/send`.
pub struct MailpitTransport {
    settings: Mailpit,
    target: Target,
    /// The framework's client for a provider's API: it follows no redirects and never retries, so a queued email's
    /// tries are the only ones. Each transport has its own, so its pooled connections belong to the runtime that
    /// built it, not to one an earlier test dropped.
    client: Client,
}

impl MailpitTransport {
    /// Sends with these settings, as the mailer `mailer`.
    ///
    /// # Errors
    ///
    /// Fails when the address is not an `http` or `https` URL, naming `MAILPIT_URL`.
    pub fn new(mailer: &str, settings: Mailpit) -> laravel::Result<Self> {
        let target = settings.target(mailer)?;

        Ok(Self {
            settings,
            target,
            client: Client::for_provider(),
        })
    }
}

impl Transport for MailpitTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let payload = payload(email, attachments(email).await?);

        let mut request = self
            .client
            .post(&self.target.send)
            .json(payload)
            .timeout(self.settings.timeout);
        if let Some((user, password)) = &self.target.credentials {
            request = request.basic_auth(user, password);
        }
        let response = request.send().await.with_context(|| {
            format!(
                "couldn't reach Mailpit at {}: is it running, and is `MAILPIT_URL` its address?",
                self.settings.shown()
            )
        })?;
        if !response.successful() {
            return Err(laravel::Error::new(500, Rejection::new(response)));
        }

        #[derive(Deserialize)]
        struct Sent {
            #[serde(rename = "ID")]
            id: String,
        }
        let sent: Sent = response.json().with_context(|| {
            format!(
                "Mailpit at {} took the email but answered without its ID: is `MAILPIT_URL` Mailpit's address?",
                self.settings.shown()
            )
        })?;

        Ok(SentMessage::new(sent.id))
    }
}

/// The body of Mailpit's send API, as its OpenAPI document names the fields.
#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Payload<'a> {
    from: Contact<'a>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    to: Vec<Contact<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cc: Vec<Contact<'a>>,
    /// Addresses only: the API takes no name for a blind copy.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    bcc: Vec<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reply_to: Vec<Contact<'a>>,
    subject: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(rename = "HTML", skip_serializing_if = "Option::is_none")]
    html: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<Attachment>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<&'a str, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Contact<'a> {
    email: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

impl<'a> From<&'a Address> for Contact<'a> {
    fn from(address: &'a Address) -> Self {
        Self {
            email: address.email(),
            name: address.name(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Attachment {
    filename: String,
    content_type: String,
    /// Base64.
    content: String,
    #[serde(rename = "ContentID", skip_serializing_if = "Option::is_none")]
    content_id: Option<String>,
}

fn payload<'a>(email: &'a Email, attachments: Vec<Attachment>) -> Payload<'a> {
    let contacts = |addresses: &'a [Address]| addresses.iter().map(Contact::from).collect::<Vec<_>>();
    let domain = email
        .from()
        .email()
        .rsplit_once('@')
        .map_or("localhost", |(_, domain)| domain);
    let mut headers = email
        .headers()
        .iter()
        .map(|(key, value)| (key.as_str(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    // The email's ID at the sender's domain, as the framework's own MIME has it, so a retry keeps its Message-ID.
    // The framework lets no message set the header itself.
    headers.insert("Message-ID", format!("<{}@{domain}>", email.id()));

    Payload {
        from: email.from().into(),
        to: contacts(email.to()),
        cc: contacts(email.cc()),
        bcc: email.bcc().iter().map(Address::email).collect(),
        reply_to: contacts(email.reply_to()),
        subject: email.subject(),
        text: email.text(),
        html: email.html(),
        attachments,
        headers,
        // Mailpit's tags are plain labels; it shows `name=value` as `name value`.
        tags: email
            .tags()
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect(),
    }
}

/// Every attachment with its bytes, a URL attachment downloaded here since Mailpit fetches nothing. An inline image
/// keeps its content ID only when the email has HTML to show it in, as in the framework's own MIME.
async fn attachments(email: &Email) -> laravel::Result<Vec<Attachment>> {
    let mut attachments = Vec::with_capacity(email.attachments().len());
    for attachment in email.attachments() {
        attachments.push(Attachment {
            filename: attachment.file_name().to_owned(),
            content_type: attachment.mime_type().to_owned(),
            content: STANDARD.encode(attachment.bytes().await?),
            content_id: attachment
                .content_id()
                .filter(|_| email.html().is_some())
                .map(str::to_owned),
        });
    }

    Ok(attachments)
}
