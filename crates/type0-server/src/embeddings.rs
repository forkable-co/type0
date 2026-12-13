//! Bring-your-own text embeddings for semantic search — type0's config + provider selection.
//!
//! The OpenAI-compatible `/v1/embeddings` client and the deterministic mock now live in the shared
//! `zero-llm` crate ([`zero_llm::EmbeddingProvider`] + [`zero_llm::OpenAiEmbedder`] /
//! [`zero_llm::MockEmbedder`]); this module just keeps type0's config shape and maps it onto the
//! right provider. [`crate::search`] fuses the cosine ranking with BM25.

use std::sync::Arc;
use std::time::Duration;

use zero_llm::{EmbeddingProvider, MockEmbedder, OpenAiEmbedder};

/// A text-embedding provider — the shared `zero-llm` trait object, held in `AppState`.
pub type Embedder = dyn EmbeddingProvider;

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
    /// Build the embedder, or `None` if the provider is unset/unknown or a compatible endpoint names
    /// no `base_url`.
    pub fn build(&self) -> Option<Arc<Embedder>> {
        match self.provider.trim() {
            "mock" => Some(Arc::new(MockEmbedder)),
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
                let base_url = base_url.unwrap_or_else(|| "https://api.openai.com/v1".into());
                Some(Arc::new(OpenAiEmbedder::with_client(
                    client(),
                    api_key,
                    model,
                    base_url,
                )))
            }
            _ => None,
        }
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("reqwest client")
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
        assert!(matches!(
            e.as_deref().map(EmbeddingProvider::name),
            Some("openai")
        ));
    }

    #[test]
    fn compatible_provider_requires_base_url_but_openai_defaults() {
        assert!(
            cfg("vllm", None, None).build().is_none(),
            "no endpoint → off"
        );
        // "openai" alone still defaults to the public endpoint.
        assert!(cfg("openai", None, Some("sk-x")).build().is_some());
        assert!(cfg("mock", None, None).build().is_some());
        assert!(cfg("nonsense", None, None).build().is_none());
    }
}
