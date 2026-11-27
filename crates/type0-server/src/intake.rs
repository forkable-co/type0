//! Inbound intake adapters (docs/contract.md §14). type0 stays provider-agnostic: a host's email
//! provider (SendGrid Inbound Parse, Mailgun, Postmark, SES→SNS, …) is received by the host's glue,
//! which POSTs a **normalized** message here with the service token. An inbound email becomes an
//! `incoming` message on the named channel — threaded onto the contact's most recent open
//! conversation, or starting a new one — and runs the same routing + triage as the widget.

use crate::{require_admin, ApiError, ApiResult, AppState, Caller};
use axum::{extract::State, http::StatusCode, response::IntoResponse, Extension, Json};
use serde::Deserialize;
use serde_json::json;
use type0_core::{MessageType, NewConversation, NewMessage};

#[derive(Deserialize)]
pub(crate) struct EmailIntake {
    /// The channel (product inbox) this email arrived on.
    channel: String,
    /// Sender email address (used to find-or-create the contact).
    from: String,
    #[serde(default)]
    from_name: Option<String>,
    #[serde(default)]
    subject: Option<String>,
    /// Plain-text body.
    text: String,
}

/// `POST /api/v1/intake/email` — turn a normalized inbound email into a conversation message.
pub(crate) async fn email(
    State(st): State<AppState>,
    Extension(caller): Extension<Caller>,
    Json(b): Json<EmailIntake>,
) -> ApiResult<impl IntoResponse> {
    require_admin(&caller)?;
    let from = b.from.trim();
    if from.is_empty() || b.text.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable",
            "`from` and `text` are required",
        ));
    }
    if st.channel_by_token(&b.channel).is_none() {
        return Err(ApiError::not_found("channel"));
    }

    // Find-or-create the contact by email.
    let contact = match st.store.get_contact_by_email(from).await {
        Ok(c) => c,
        Err(_) => {
            st.store
                .create_contact(
                    Some(from.to_string()),
                    b.from_name.clone(),
                    Some(from.to_string()),
                )
                .await?
        }
    };

    // Thread onto the contact's most recent open conversation on this channel, else start a new one.
    let (conv, is_new) = match st
        .store
        .latest_open_conversation_for_contact(contact.id, &b.channel)
        .await?
    {
        Some(c) => (c, false),
        None => {
            let c = st
                .store
                .create_conversation(NewConversation {
                    channel: b.channel.clone(),
                    contact_id: contact.id,
                    priority: None,
                })
                .await?;
            st.publish(
                c.id,
                "conversation.created",
                None,
                serde_json::to_value(&c).unwrap_or_default(),
            );
            (c, true)
        }
    };

    // On a new thread, keep the subject as the first line of context.
    let content = match &b.subject {
        Some(s) if is_new && !s.trim().is_empty() => format!("Subject: {}\n\n{}", s.trim(), b.text),
        _ => b.text.clone(),
    };
    let msg = st
        .store
        .create_message(
            conv.id,
            NewMessage {
                content,
                message_type: MessageType::Incoming,
                private: false,
            },
        )
        .await?;
    st.publish(
        conv.id,
        "message.created",
        Some(msg.id),
        serde_json::to_value(&msg).unwrap_or_default(),
    );

    // Same triage as the widget: route (team/P1), then suggest help articles.
    crate::routing::apply(&st, conv.id, Some(&b.text)).await;
    crate::routing::maybe_suggest_articles(&st, conv.id, &b.text).await;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "conversation_id": conv.id,
            "message_id": msg.id,
            "contact_id": contact.id,
            "new_conversation": is_new,
        })),
    ))
}
