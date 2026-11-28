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
    /// `"mock"`, or an OpenAI-compatible endpoint: `"openai"` | `"openai-compatible"` | `"vllm"` |
    /// `"ollama"` | `"local"` (the latter reached via `base_url`, with an optional key). Anything
    /// else / absent ⇒ semantic search off.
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
            // Any OpenAI-compatible `/v1/embeddings` endpoint — OpenAI itself, or a self-hosted server
            // (vLLM, Ollama, LM Studio, a gateway) reached via `base_url`. The API key is optional:
            // local endpoints are often unauthenticated. A non-OpenAI provider must name its endpoint.
            "openai" | "openai-compatible" | "vllm" | "ollama" | "local" => {
                let api_key = self.api_key.clone().filter(|s| !s.trim().is_empty());
                let model = self
                    .model
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "text-embedding-3-small".into());
                let base_url = self.base_url.clone().filter(|s| !s.trim().is_empty());
                if self.provider.trim() != "openai" && base_url.is_none() {
                    return None; // a compatible endpoint has no sensible default URL
                }
                let base_url = base_url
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

/// Any OpenAI-compatible `/v1/embeddings` endpoint. `api_key` is optional (unauthenticated local
/// servers).
pub struct OpenAiEmbedder {
    client: reqwest::Client,
    api_key: Option<String>,
    model: String,
    base_url: String,
}

impl OpenAiEmbedder {
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let body = serde_json::json!({ "model": self.model, "input": texts });
        let mut req = self
            .client
            .post(format!("{}/embeddings", self.base_url))
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(provider: &str, base_url: Option<&str>, key: Option<&str>) -> EmbeddingConfig {
        EmbeddingConfig {
            provider: provider.into(),
            model: None,
            api_key: key.map(Into::into),
            base_url: base_url.map(Into::into),
        }
    }

    #[test]
    fn local_vllm_builds_without_a_key() {
        // A keyless, self-hosted OpenAI-compatible endpoint (e.g. vLLM over Tailscale).
        let e = cfg("vllm", Some("http://box:8000/v1"), None).build();
        match e {
            Some(Embedder::OpenAi(o)) => {
                assert_eq!(o.base_url, "http://box:8000/v1");
                assert!(o.api_key.is_none(), "no auth header for keyless endpoint");
            }
            _ => panic!("expected OpenAi embedder"),
        }
    }

    #[test]
    fn compatible_provider_requires_base_url_but_openai_defaults() {
        assert!(
            cfg("vllm", None, None).build().is_none(),
            "no endpoint → off"
        );
        // "openai" alone still defaults to the public endpoint.
        assert!(matches!(
            cfg("openai", None, Some("sk-x")).build(),
            Some(Embedder::OpenAi(_))
        ));
        assert!(cfg("nonsense", None, None).build().is_none());
    }
}
