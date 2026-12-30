//! Accepting id0 (suite shared sign-in) tokens — the flagged, additive client path.
//!
//! type0 authenticates the Application API with the service `api_token` or an agent
//! session token (`src/auth.rs`). When id0's JWKS is configured (`ID0_JWKS_URL` /
//! `ID0_JWKS_JSON`), type0 ALSO accepts an id0-issued RS256 JWT on
//! `Authorization: Bearer`, and `/enter?token=` lets the gateway launch the
//! dashboard with one.
//!
//! Projection. Unlike grid0/word0/pdf0 (uuid ids, a tenant per org), type0 is a
//! single-tenant helpdesk whose `Agent` ids are autoincrement `i64` — so an id0
//! `sub` can't be reused as an agent id. type0 maps the token by **email**: a
//! valid id0 JWT carrying the **`type0` entitlement** resolves to the agent with
//! that email, provisioning one (role `agent`, never auto-admin) on first arrival.
//! The entitlement is the gate — the org entitled to type0 is this deployment's
//! support team. A token without it is rejected; agents are never auto-promoted.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use type0_core::Agent;

use crate::AppState;

/// The product key type0 requires in a token's entitlements before serving it.
const PRODUCT: &str = "type0";

/// id0 client config, read from the environment in `run()`.
pub struct Id0Config {
    pub jwks_json: Option<String>,
    pub jwks_url: Option<String>,
    pub issuer: String,
    pub audience: String,
}

impl Id0Config {
    /// Read `ID0_JWKS_URL` / `ID0_JWKS_JSON` (+ `ID0_ISSUER` / `ID0_AUDIENCE`) from
    /// the environment. `None` ⇒ id0 not configured (shared sign-in off).
    pub fn from_env() -> Option<Self> {
        let jwks_json = std::env::var("ID0_JWKS_JSON").ok().filter(|s| !s.is_empty());
        let jwks_url = std::env::var("ID0_JWKS_URL").ok().filter(|s| !s.is_empty());
        (jwks_json.is_some() || jwks_url.is_some()).then(|| Self {
            jwks_json,
            jwks_url,
            issuer: std::env::var("ID0_ISSUER").unwrap_or_else(|_| "id0".into()),
            audience: std::env::var("ID0_AUDIENCE").unwrap_or_else(|_| "0-suite".into()),
        })
    }
}

/// The subset of the Keycloak token type0 reads.
#[derive(Deserialize)]
struct Id0Claims {
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    organization: HashMap<String, OrgClaim>,
}

#[derive(Deserialize)]
struct OrgClaim {
    #[serde(default)]
    entitlements: Vec<String>,
}

impl Id0Claims {
    /// Whether any org the token carries is entitled to type0.
    fn entitled(&self) -> bool {
        self.organization
            .values()
            .any(|o| o.entitlements.iter().any(|e| e == PRODUCT))
    }
}

/// Validates id0 tokens against id0's published JWKS. Built once at startup.
pub struct Verifier {
    keys: HashMap<String, DecodingKey>,
    validation: Validation,
}

impl Verifier {
    /// Build from config: inline JWKS JSON if given, else fetch the JWKS URL once.
    pub async fn from_config(cfg: &Id0Config) -> Result<Self, String> {
        let jwks_json = match (&cfg.jwks_json, &cfg.jwks_url) {
            (Some(json), _) => json.clone(),
            (None, Some(url)) => reqwest::Client::new()
                .get(url)
                .send()
                .await
                .map_err(|e| format!("fetching ID0_JWKS_URL {url}: {e}"))?
                .error_for_status()
                .map_err(|e| format!("fetching ID0_JWKS_URL {url}: {e}"))?
                .text()
                .await
                .map_err(|e| format!("reading ID0_JWKS_URL {url}: {e}"))?,
            (None, None) => {
                return Err("id0 config has neither ID0_JWKS_JSON nor ID0_JWKS_URL".into());
            }
        };
        Self::from_jwks_json(&jwks_json, &cfg.issuer, &cfg.audience)
    }

    /// Build from a JWKS JSON document and the expected issuer/audience.
    pub fn from_jwks_json(jwks_json: &str, issuer: &str, audience: &str) -> Result<Self, String> {
        let doc: serde_json::Value =
            serde_json::from_str(jwks_json).map_err(|e| format!("JWKS is not valid JSON: {e}"))?;
        let mut keys = HashMap::new();
        for k in doc["keys"].as_array().into_iter().flatten() {
            let (Some(kid), Some(n), Some(e)) =
                (k["kid"].as_str(), k["n"].as_str(), k["e"].as_str())
            else {
                continue;
            };
            let key = DecodingKey::from_rsa_components(n, e)
                .map_err(|e| format!("bad RSA key in JWKS: {e}"))?;
            keys.insert(kid.to_string(), key);
        }
        if keys.is_empty() {
            return Err("JWKS contained no usable RSA keys".into());
        }

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(std::slice::from_ref(&issuer.to_string()));
        validation.set_audience(std::slice::from_ref(&audience.to_string()));
        Ok(Self { keys, validation })
    }

    /// Validate a token (signature, `kid`, `iss`, `aud`, `exp`) and return its claims.
    fn verify(&self, token: &str) -> Option<Id0Claims> {
        let header = jsonwebtoken::decode_header(token).ok()?;
        let kid = header.kid?;
        let key = self.keys.get(&kid)?;
        jsonwebtoken::decode::<Id0Claims>(token, key, &self.validation)
            .ok()
            .map(|d| d.claims)
    }
}

/// Resolve a bearer token to the type0 agent it stands for via id0: validate it,
/// require the `type0` entitlement, then look up (or provision, role `agent`) the
/// agent with the token's email. `None` ⇒ not a valid/entitled id0 token (the
/// caller falls through to service-token / session auth). A non-JWT (e.g. a type0
/// session token) fails `verify` fast and returns `None`.
pub(crate) async fn resolve_agent(st: &AppState, token: &str) -> Option<Agent> {
    let verifier = st.id0.as_ref()?;
    let claims = verifier.verify(token)?;
    if !claims.entitled() {
        tracing::debug!("id0 token valid but org not entitled to type0");
        return None;
    }
    let email = claims.email.trim();
    if email.is_empty() {
        return None;
    }
    match st.store.agent_auth(email).await {
        Ok((agent, _hash)) => Some(agent),
        Err(_) => provision(st, email, &claims.name).await,
    }
}

/// Provision an SSO agent (role `agent`) with an unusable local password — they
/// sign in through id0, never `/auth/login`. Best-effort: on a race another worker
/// may have created it, so we re-read on insert failure.
async fn provision(st: &AppState, email: &str, name: &str) -> Option<Agent> {
    // A random, discarded password → a hash no one can reproduce. SSO agents never
    // use password login.
    let throwaway = format!("{}{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let hash = type0_auth::hash_password(&throwaway).ok()?;
    let display = if name.trim().is_empty() { email } else { name };
    match st.store.create_agent(email, display, &hash, "agent").await {
        Ok(agent) => {
            tracing::info!("provisioned id0 SSO agent {email}");
            Some(agent)
        }
        Err(_) => st.store.agent_auth(email).await.ok().map(|(a, _)| a),
    }
}

/// `GET /enter?token=…` — the gateway's iframe entry point. Validate an id0 token,
/// resolve/provision the agent, mint a type0 agent **session** (long-lived, sliding),
/// and redirect into the dashboard carrying it in the URL fragment (`/app/#t=…`),
/// which the SPA reads once and stores as its bearer. No-op unless id0 is configured.
#[derive(Deserialize)]
pub struct EnterQuery {
    token: String,
}

pub async fn enter(State(st): State<AppState>, Query(q): Query<EnterQuery>) -> Response {
    let Some(agent) = resolve_agent(&st, &q.token).await else {
        return (StatusCode::UNAUTHORIZED, "id0 token rejected").into_response();
    };
    let token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let expires = time::OffsetDateTime::now_utc().unix_timestamp() + st.session_ttl_secs;
    if st.store.create_session(&token, agent.id, expires).await.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "could not start session").into_response();
    }
    Redirect::to(&format!("/app/#t={token}")).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JWKS: &str = r#"{"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"id0-1","n":"0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v-65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08qNLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8awapJzKnqDKgw","e":"AQAB"}]}"#;

    fn mkv(jwks: &str) -> Result<Verifier, String> {
        Verifier::from_jwks_json(jwks, "id0", "0-suite")
    }

    #[test]
    fn builds_a_verifier_from_a_jwks() {
        assert!(mkv(SAMPLE_JWKS).expect("verifier").keys.contains_key("id0-1"));
    }

    #[test]
    fn rejects_an_empty_or_garbage_jwks() {
        assert!(mkv(r#"{"keys":[]}"#).is_err());
        assert!(mkv("not json").is_err());
    }

    #[test]
    fn a_non_token_never_validates() {
        let v = mkv(SAMPLE_JWKS).unwrap();
        assert!(v.verify("not.a.jwt").is_none());
        assert!(v.verify("").is_none());
    }

    #[test]
    fn entitlement_gate() {
        let with = Id0Claims {
            email: "a@b.c".into(),
            name: "A".into(),
            organization: HashMap::from([(
                "acme".into(),
                OrgClaim { entitlements: vec!["type0".into()] },
            )]),
        };
        assert!(with.entitled());
        let without = Id0Claims {
            email: "a@b.c".into(),
            name: "A".into(),
            organization: HashMap::from([(
                "acme".into(),
                OrgClaim { entitlements: vec!["grid0".into()] },
            )]),
        };
        assert!(!without.entitled());
    }
}
