//! Rule-based routing & triage (docs/contract.md §9.1). When a conversation is created and when an
//! incoming message arrives, type0 evaluates an ordered ruleset to route the conversation to a
//! **team**, raise its **priority** (P1 identification), and — if enabled — auto-assign it to the
//! **least-loaded** member of that team.
//!
//! Routing is *initial triage*: it only fills fields that are still unset, so it never clobbers an
//! agent's later decision (or an earlier rule's). It runs inline and is a no-op once a conversation
//! is triaged, so re-running it on every message is safe.

use crate::AppState;
use serde::Deserialize;
use type0_core::{ConversationPatch, Priority, Status};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RoutingConfig {
    #[serde(default)]
    pub rules: Vec<RoutingRule>,
    /// Team to route to when no rule names one.
    #[serde(default)]
    pub default_team: Option<String>,
    /// Auto-assign a routed conversation to the least-loaded active member of its team.
    #[serde(default)]
    pub auto_assign: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RoutingRule {
    #[serde(rename = "match", default)]
    pub on: RoutingMatch,
    #[serde(default)]
    pub set: RoutingSet,
}

/// All present conditions must hold. `any_keyword` matches when the message text contains any listed
/// keyword (case-insensitive); a keyword rule never matches a conversation-creation event (no text).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct RoutingMatch {
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub any_keyword: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RoutingSet {
    pub team: Option<String>,
    pub priority: Option<Priority>,
}

impl RoutingMatch {
    fn matches(&self, product: &str, channel: &str, text: Option<&str>) -> bool {
        if let Some(p) = &self.product {
            if !p.eq_ignore_ascii_case(product) {
                return false;
            }
        }
        if let Some(c) = &self.channel {
            if c != channel {
                return false;
            }
        }
        if !self.any_keyword.is_empty() {
            let hay = text.unwrap_or("").to_lowercase();
            if !self
                .any_keyword
                .iter()
                .any(|k| hay.contains(&k.to_lowercase()))
            {
                return false;
            }
        }
        true
    }
}

/// Parse `TYPE0_ROUTING` JSON; a malformed value disables routing rather than failing boot.
pub fn parse(json: &str) -> RoutingConfig {
    serde_json::from_str(json).unwrap_or_else(|e| {
        tracing::error!("invalid TYPE0_ROUTING, routing disabled: {e}");
        RoutingConfig::default()
    })
}

impl RoutingConfig {
    fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.default_team.is_none()
    }
}

/// Evaluate the ruleset against a conversation (and optional new message text) and apply the triage
/// decision to any still-unset fields. Fire-and-forget: errors are logged, not surfaced to callers.
pub async fn apply(st: &AppState, conversation_id: i64, text: Option<&str>) {
    if st.routing.is_empty() {
        return;
    }
    let conv = match st.store.get_conversation(conversation_id).await {
        Ok(c) => c,
        Err(_) => return,
    };
    let product = st
        .channel_by_token(&conv.channel)
        .map(|c| c.product_key().to_string())
        .unwrap_or_else(|| conv.channel.clone());

    // First rule to name a field wins that field; fields are independent.
    let mut team_name: Option<String> = None;
    let mut priority: Option<Priority> = None;
    for rule in &st.routing.rules {
        if rule.on.matches(&product, &conv.channel, text) {
            if team_name.is_none() {
                team_name = rule.set.team.clone();
            }
            if priority.is_none() {
                priority = rule.set.priority;
            }
        }
    }
    // The default team is a fallback once we've seen message content — not at conversation creation,
    // where it would pre-empt the keyword rules that fire on the first incoming message.
    if team_name.is_none() && text.is_some() {
        team_name.clone_from(&st.routing.default_team);
    }

    // Resolve a team name to an id (unknown team ⇒ skip team routing, keep going).
    let routed_team = match &team_name {
        Some(name) => match st.store.get_team_by_name(name).await {
            Ok(t) => Some(t.id),
            Err(_) => {
                tracing::warn!("routing: rule referenced unknown team \"{name}\"");
                None
            }
        },
        None => None,
    };

    // Only fill unset fields (initial triage never overrides a human/earlier decision).
    let mut patch = ConversationPatch::default();
    let mut changed = false;
    if conv.team_id.is_none() {
        if let Some(tid) = routed_team {
            patch.team_id = Some(Some(tid));
            changed = true;
        }
    }
    if matches!(conv.priority, Priority::None) {
        if let Some(p) = priority {
            patch.priority = Some(p);
            changed = true;
        }
    }

    // Auto-assign to the least-loaded member of the effective team, if unassigned.
    let effective_team = conv.team_id.or_else(|| patch.team_id.flatten());
    if st.routing.auto_assign && conv.assignee_id.is_none() {
        if let Some(tid) = effective_team {
            if let Ok(Some(agent_id)) = st.store.least_loaded_member(tid).await {
                patch.assignee_id = Some(Some(agent_id));
                if matches!(conv.status, Status::Pending) {
                    patch.status = Some(Status::Open);
                }
                changed = true;
            }
        }
    }

    if !changed {
        return;
    }
    match st.store.update_conversation(conversation_id, patch).await {
        Ok(updated) => st.publish(
            updated.id,
            "conversation.updated",
            None,
            serde_json::to_value(&updated).unwrap_or_default(),
        ),
        Err(e) => tracing::error!("routing: could not update conversation {conversation_id}: {e}"),
    }
}
