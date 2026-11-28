//! Bring-your-own text embeddings for semantic search.
//!
//! An [`Embedder`] turns text into a vector; cosine similarity between a query vector and each
//! article's vector gives a semantic ranking, which [`crate::search`] fuses with BM25. Providers are
//! an enum (no `dyn`/async-trait): a deterministic `Mock` for tests/dev and an OpenAI-compatible HTTP
//! provider (any `/v1/embeddings` endpoint). Vectors are cached per server, so this is config-only —
//! no schema change.

use std::time::Duration;

/// Configuration for the embedding provider (`TYPE0_EMBEDDINGS` JSON / `[embeddings]` TOML).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct EmbeddingConfig {
    /// `"mock"` | `"openai"` (anything else / absent ⇒ semantic search off).
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    /// OpenAI-compatible base, default `https://api.openai.com/v1`.
    #[serde(default)]
    pub base_url: Option<String>,
}

impl EmbeddingConfig {
    /// Build the embedder, or `None` if the provider is unset/unknown or a key is missing.
    pub fn build(&self) -> Option<Embedder> {
        match self.provider.trim() {
            "mock" => Some(Embedder::Mock),
            "openai" => {
                let api_key = self.api_key.clone().filter(|s| !s.trim().is_empty())?;
                let model = self
                    .model
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "text-embedding-3-small".into());
                let base_url = self
                    .base_url
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "https://api.openai.com/v1".into())
                    .trim_end_matches('/')
                    .to_string();
                Some(Embedder::OpenAi(OpenAiEmbedder {
                    client: client(),
                    api_key,
                    model,
                    base_url,
                }))
            }
            _ => None,
        }
    }
}

/// A text-embedding provider.
pub enum Embedder {
    /// Deterministic, no-network hashed bag-of-words — for tests and local dev.
    Mock,
    OpenAi(OpenAiEmbedder),
}

impl Embedder {
    /// Embed a batch of texts into vectors (one per input, all the same dimension).
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        match self {
            Embedder::Mock => Ok(texts.iter().map(|t| mock_vector(t)).collect()),
            Embedder::OpenAi(o) => o.embed(texts).await,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Embedder::Mock => "mock",
            Embedder::OpenAi(_) => "openai",
        }
    }
}

const MOCK_DIMS: usize = 64;

/// Deterministic unit vector from hashed tokens — shared words ⇒ higher cosine. Enough to exercise
/// the hybrid plumbing without a network; real semantics need a real provider.
fn mock_vector(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; MOCK_DIMS];
    for tok in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
    {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in tok.to_ascii_lowercase().bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        v[(h as usize) % MOCK_DIMS] += 1.0;
    }
    l2_normalize(&mut v);
    v
}

fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("reqwest client")
}

/// Any OpenAI-compatible `/v1/embeddings` endpoint.
pub struct OpenAiEmbedder {
    client: reqwest::Client,
    api_key: String,
    model: String,
    base_url: String,
}

impl OpenAiEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let body = serde_json::json!({ "model": self.model, "input": texts });
        let resp = self
            .client
            .post(format!("{}/embeddings", self.base_url))
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("embeddings HTTP {}", resp.status()));
        }
        let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let data = v["data"].as_array().ok_or("embeddings: no data array")?;
        let mut out = Vec::with_capacity(data.len());
        for d in data {
            let emb = d["embedding"]
                .as_array()
                .ok_or("embeddings: no embedding array")?
                .iter()
                .map(|x| x.as_f64().unwrap_or(0.0) as f32)
                .collect();
            out.push(emb);
        }
        Ok(out)
    }
}
