use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::ErrorContext as _;
use laravel::http::client::Client;
use laravel::mail::{Address, Email, SentMessage, Transport};
use serde::{Deserialize, Serialize};

use crate::Scaleway;
use crate::error::Rejection;

/// The framework's client for a provider's API: it follows no redirects, so the key reaches only Scaleway, and
/// never retries, so a queued email's tries are the only ones.
static CLIENT: LazyLock<Client> = LazyLock::new(Client::for_provider);

/// Sends email with Scaleway's `POST /transactional-email/v1alpha1/regions/{region}/emails`.
pub struct ScalewayTransport {
    settings: Scaleway,
}

impl ScalewayTransport {
    /// Sends with these settings, as the mailer `mailer`.
    ///
    /// # Errors
    ///
    /// Fails when a value the transport needs is empty, naming the variable that sets it.
    pub fn new(mailer: &str, settings: Scaleway) -> laravel::Result<Self> {
        settings.check(mailer)?;

        Ok(Self { settings })
    }
}

impl Transport for ScalewayTransport {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let attachments = attachments(email).await?;
        let payload = payload(&self.settings.project_id, email, attachments);

        let response = CLIENT
            .post(self.settings.url())
            .header("X-Auth-Token", &self.settings.secret_key)
            .json(payload)
            .timeout(self.settings.timeout)
            .send()
            .await
            .context("couldn't send the email to Scaleway")?;
        if !response.successful() {
            return Err(laravel::Error::new(500, Rejection::new(response)));
        }

        // One entry per recipient; they share the message's ID.
        #[derive(Deserialize)]
        struct Created {
            emails: Vec<CreatedEmail>,
        }
        #[derive(Deserialize)]
        struct CreatedEmail {
            message_id: String,
        }
        let created: Created = response.json()?;

        Ok(created
            .emails
            .into_iter()
            .next()
            .map_or_else(SentMessage::default, |email| SentMessage::new(email.message_id)))
    }
}

#[derive(Serialize)]
struct Payload<'a> {
    project_id: &'a str,
    from: Contact<'a>,
    to: Vec<Contact<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cc: Vec<Contact<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    bcc: Vec<Contact<'a>>,
    subject: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    html: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<Attachment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    additional_headers: Vec<Header>,
}

#[derive(Serialize)]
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
struct Attachment {
    name: String,
    #[serde(rename = "type")]
    mime_type: String,
    /// Base64.
    content: String,
}

#[derive(Serialize)]
struct Header {
    key: String,
    value: String,
}

fn payload<'a>(project_id: &'a str, email: &'a Email, attachments: Vec<Attachment>) -> Payload<'a> {
    let contacts = |addresses: &'a [Address]| addresses.iter().map(Contact::from).collect::<Vec<_>>();
    // The API has no field for replies; its guide sends them as a header.
    // A `Reply-To` header the message sets itself wins.
    let has_reply_to = email
        .headers()
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("reply-to"));
    let reply_to = (!email.reply_to().is_empty() && !has_reply_to).then(|| Header {
        key: "Reply-To".into(),
        value: email
            .reply_to()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
    });
    let additional_headers = reply_to
        .into_iter()
        .chain(email.headers().iter().map(|(key, value)| Header {
            key: key.clone(),
            value: value.clone(),
        }))
        .collect();

    Payload {
        project_id,
        from: email.from().into(),
        to: contacts(email.to()),
        cc: contacts(email.cc()),
        bcc: contacts(email.bcc()),
        subject: email.subject(),
        text: email.text(),
        html: email.html(),
        attachments,
        additional_headers,
    }
}

async fn attachments(email: &Email) -> laravel::Result<Vec<Attachment>> {
    let mut attachments = Vec::with_capacity(email.attachments().len());
    for attachment in email.attachments() {
        if let Some(content_id) = attachment.content_id() {
            return Err(laravel::Error::msg(format!(
                "Scaleway's API can't send inline images, so `{}` can't be embedded as `cid:{content_id}`; attach it instead",
                attachment.file_name()
            )));
        }
        attachments.push(Attachment {
            name: attachment.file_name().to_owned(),
            mime_type: attachment.mime_type().to_owned(),
            content: STANDARD.encode(attachment.bytes().await?),
        });
    }

    Ok(attachments)
}
