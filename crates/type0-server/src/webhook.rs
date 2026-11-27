//! Outbound webhook delivery (docs/contract.md §8) and the triage hook (§9).
//!
//! A background task subscribes to the event bus and POSTs signed events to configured subscriptions.
//! `message.created` is delivered **only for `incoming` messages**, so a host's own `outgoing` reply
//! (the triage bot answering) never loops back to it — that's the whole triage-hook contract.

use crate::StreamEvent;
use serde::Deserialize;
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

#[derive(Clone, Debug, Deserialize)]
pub struct WebhookSubscription {
    pub url: String,
    pub secret: String,
    /// Event names to deliver; empty = all. A triage hook subscribes to `message.created`.
    #[serde(default)]
    pub events: HashSet<String>,
    /// By default `message.created` is delivered only for `incoming` messages (triage loop-safety).
    /// An outbound integration (e.g. email send) sets this to also receive `outgoing`/`activity`.
    #[serde(default)]
    pub include_outgoing: bool,
}

/// Whether a subscription should receive this event. Applies the `events` allowlist, and the
/// triage loop-safety rule: a non-`incoming` `message.created` is delivered only to subscriptions
/// that opted in with `include_outgoing`.
fn should_deliver(sub: &WebhookSubscription, event: &str, message_type: Option<&str>) -> bool {
    if !sub.events.is_empty() && !sub.events.contains(event) {
        return false;
    }
    if event == "message.created" && message_type != Some("incoming") && !sub.include_outgoing {
        return false;
    }
    true
}

/// Parse a `TYPE0_WEBHOOKS` JSON array; invalid or empty yields no subscriptions.
pub fn parse_subscriptions(json: &str) -> Vec<WebhookSubscription> {
    serde_json::from_str(json).unwrap_or_default()
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Spawn the dispatcher. No-op when there are no subscriptions.
pub fn spawn_dispatcher(mut rx: broadcast::Receiver<StreamEvent>, subs: Vec<WebhookSubscription>) {
    if subs.is_empty() {
        return;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("reqwest client");

    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    let msg_type = ev.data.get("type").and_then(|v| v.as_str());
                    for sub in &subs {
                        if !should_deliver(sub, ev.event, msg_type) {
                            continue;
                        }
                        let payload = serde_json::json!({
                            "event": ev.event,
                            "timestamp": now_secs(),
                            "delivery_id": uuid::Uuid::new_v4().to_string(),
                            "data": ev.data,
                        });
                        tokio::spawn(deliver(client.clone(), sub.clone(), payload));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::warn!("webhook dispatcher lagged, dropped {n} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Deliver one event with signature + bounded retry/backoff (contract §8).
async fn deliver(client: reqwest::Client, sub: WebhookSubscription, payload: serde_json::Value) {
    let body = serde_json::to_vec(&payload).unwrap_or_default();
    let ts = payload
        .get("timestamp")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .to_string();
    let delivery = payload
        .get("delivery_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let sig = type0_auth::webhook_signature(&sub.secret, &ts, &body);

    // Immediate, then backoff.
    for (attempt, wait) in [0u64, 10, 60].into_iter().enumerate() {
        if wait > 0 {
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        let res = client
            .post(&sub.url)
            .header("content-type", "application/json")
            .header("X-Type0-Signature", &sig)
            .header("X-Type0-Timestamp", &ts)
            .header("X-Type0-Delivery", &delivery)
            .body(body.clone())
            .send()
            .await;
        match res {
            Ok(r) if r.status().is_success() => return,
            Ok(r) => tracing::warn!(
                "webhook {} attempt {} -> {}",
                sub.url,
                attempt + 1,
                r.status()
            ),
            Err(e) => tracing::warn!("webhook {} attempt {} error: {e}", sub.url, attempt + 1),
        }
    }
    tracing::warn!("webhook {} dropped after retries", sub.url);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(events: &[&str], include_outgoing: bool) -> WebhookSubscription {
        WebhookSubscription {
            url: "http://h".into(),
            secret: "s".into(),
            events: events.iter().map(|s| s.to_string()).collect(),
            include_outgoing,
        }
    }

    #[test]
    fn delivery_rules() {
        // Triage hook (default): incoming delivered, outgoing/activity suppressed (loop-safety).
        let triage = sub(&["message.created"], false);
        assert!(should_deliver(&triage, "message.created", Some("incoming")));
        assert!(!should_deliver(
            &triage,
            "message.created",
            Some("outgoing")
        ));
        assert!(!should_deliver(
            &triage,
            "message.created",
            Some("activity")
        ));

        // Outbound integration (e.g. email send): also receives outgoing.
        let outbound = sub(&["message.created"], true);
        assert!(should_deliver(
            &outbound,
            "message.created",
            Some("outgoing")
        ));
        assert!(should_deliver(
            &outbound,
            "message.created",
            Some("incoming")
        ));

        // events allowlist still filters.
        assert!(!should_deliver(&triage, "conversation.updated", None));
        let all = sub(&[], false);
        assert!(should_deliver(&all, "conversation.updated", None));
        // even with no allowlist, a non-incoming message needs the opt-in.
        assert!(!should_deliver(&all, "message.created", Some("outgoing")));
    }
}
