//! Native SMTP sending (docs/contract.md §14). Optional: when `TYPE0_SMTP` is configured, an agent's
//! `outgoing` reply on an **email-kind** channel is sent to the contact as a real email — closing the
//! email loop without host glue. Without SMTP, outbound still works via the `include_outgoing` webhook.

use crate::AppState;
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::AsyncSmtpTransport;
use lettre::{AsyncTransport, Message, Tokio1Executor};
use serde::Deserialize;
use std::sync::Arc;
use type0_core::MessageType;

fn default_port() -> u16 {
    587
}
fn default_tls() -> String {
    "starttls".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct SmtpConfig {
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    /// Envelope/From address.
    pub from: String,
    #[serde(default)]
    pub from_name: Option<String>,
    /// `"starttls"` (default), `"tls"` (implicit), or `"none"` (plaintext, dev only).
    #[serde(default = "default_tls")]
    pub tls: String,
}

pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl Mailer {
    pub fn from_config(cfg: &SmtpConfig) -> Result<Self, String> {
        let mut builder = match cfg.tls.as_str() {
            "none" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&cfg.host),
            "tls" => {
                AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host).map_err(|e| e.to_string())?
            }
            _ => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)
                .map_err(|e| e.to_string())?,
        }
        .port(cfg.port);
        if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
            builder = builder.credentials(Credentials::new(u.clone(), p.clone()));
        }
        let from = mailbox(
            Some(&cfg.from).map(|s| s.as_str()),
            cfg.from_name.as_deref(),
            &cfg.from,
        )?;
        Ok(Mailer {
            transport: builder.build(),
            from,
        })
    }

    pub async fn send(
        &self,
        to_email: &str,
        to_name: Option<&str>,
        subject: &str,
        body: &str,
    ) -> Result<(), String> {
        let to = mailbox(Some(to_email), to_name, to_email)?;
        let email = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(subject)
            .body(body.to_string())
            .map_err(|e| e.to_string())?;
        self.transport
            .send(email)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// Build a `Name <email>` mailbox (or bare email when there's no usable name).
fn mailbox(_email: Option<&str>, name: Option<&str>, addr: &str) -> Result<Mailbox, String> {
    let spec = match name {
        Some(n) if !n.trim().is_empty() => format!("{n} <{addr}>"),
        _ => addr.to_string(),
    };
    spec.parse()
        .map_err(|e: lettre::address::AddressError| e.to_string())
}

/// If this is an agent reply on an email-kind channel and SMTP is configured, send it to the contact.
/// Fire-and-forget: failures are logged, never surfaced to the API caller.
pub(crate) async fn maybe_email_reply(
    st: &AppState,
    conversation_id: i64,
    msg: &type0_core::Message,
) {
    if msg.message_type != MessageType::Outgoing {
        return;
    }
    let Some(mailer) = st.mailer.clone() else {
        return;
    };
    let Ok(conv) = st.store.get_conversation(conversation_id).await else {
        return;
    };
    match st.channel_by_token(&conv.channel) {
        Some(ch) if ch.kind == "email" => {}
        _ => return,
    }
    let Some(email) = conv.contact.as_ref().and_then(|c| c.email.clone()) else {
        return;
    };
    let name = conv.contact.and_then(|c| c.name);
    let subject = format!("Re: your support request (#{})", conv.id);
    let content = msg.content.clone();
    send_in_background(mailer, email, name, subject, content);
}

fn send_in_background(
    mailer: Arc<Mailer>,
    email: String,
    name: Option<String>,
    subject: String,
    content: String,
) {
    tokio::spawn(async move {
        if let Err(e) = mailer
            .send(&email, name.as_deref(), &subject, &content)
            .await
        {
            tracing::warn!("email reply to {email} failed: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_builds_or_rejects() {
        let cfg: SmtpConfig = serde_json::from_str(
            r#"{"host":"localhost","port":1025,"from":"support@example.org","tls":"none"}"#,
        )
        .unwrap();
        assert_eq!(cfg.port, 1025);
        assert!(Mailer::from_config(&cfg).is_ok());

        // Default tls/port when omitted.
        let d: SmtpConfig =
            serde_json::from_str(r#"{"host":"mail.example.org","from":"a@b.org"}"#).unwrap();
        assert_eq!(d.port, 587);
        assert_eq!(d.tls, "starttls");

        // A bad From address is rejected.
        let bad: SmtpConfig =
            serde_json::from_str(r#"{"host":"h","from":"not-an-email","tls":"none"}"#).unwrap();
        assert!(Mailer::from_config(&bad).is_err());
    }
}
