//! In-process ranked search over the article corpus.
//!
//! A helpdesk knowledge base is small, so instead of a backend-specific full-text engine (SQLite
//! FTS5 / Postgres `tsvector`, each with its own migrations and availability caveats) we load the
//! candidate articles and rank them in Rust — one code path, identical on SQLite and Postgres, no
//! extension. This module does **BM25** lexical scoring; semantic (vector) ranking is fused in later.

use std::collections::HashMap;

/// A document to rank. The title is weighted higher than the body.
pub struct Doc<'a> {
    pub title: &'a str,
    pub body: &'a str,
}

const TITLE_WEIGHT: f64 = 3.0;
const K1: f64 = 1.2;
const B: f64 = 0.75;

/// Lowercase alphanumeric terms of length ≥ 2.
fn tokenize(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_ascii_lowercase())
        .collect()
}

/// BM25 scores of each doc against `query`, as `(index, score)` for docs that match, ranked highest
/// first. Title terms count `TITLE_WEIGHT`× toward term frequency, so a title hit outranks a body hit.
pub fn bm25_rank(query: &str, docs: &[Doc]) -> Vec<(usize, f64)> {
    let mut q_terms = tokenize(query);
    q_terms.sort();
    q_terms.dedup();
    if q_terms.is_empty() || docs.is_empty() {
        return Vec::new();
    }

    // Weighted term frequencies and lengths per doc.
    let mut tfs: Vec<HashMap<String, f64>> = Vec::with_capacity(docs.len());
    let mut lens: Vec<f64> = Vec::with_capacity(docs.len());
    for d in docs {
        let mut tf: HashMap<String, f64> = HashMap::new();
        for t in tokenize(d.title) {
            *tf.entry(t).or_default() += TITLE_WEIGHT;
        }
        for t in tokenize(d.body) {
            *tf.entry(t).or_default() += 1.0;
        }
        lens.push(tf.values().sum());
        tfs.push(tf);
    }
    let n = docs.len() as f64;
    let avgdl = (lens.iter().sum::<f64>() / n).max(1.0);

    let mut scores = vec![0.0f64; docs.len()];
    for term in &q_terms {
        let df = tfs.iter().filter(|tf| tf.contains_key(term)).count() as f64;
        if df == 0.0 {
            continue;
        }
        let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
        for (i, tf) in tfs.iter().enumerate() {
            if let Some(&f) = tf.get(term) {
                let denom = f + K1 * (1.0 - B + B * lens[i] / avgdl);
                scores[i] += idf * (f * (K1 + 1.0)) / denom;
            }
        }
    }

    let mut ranked: Vec<(usize, f64)> = scores
        .into_iter()
        .enumerate()
        .filter(|(_, s)| *s > 0.0)
        .collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    ranked
}

/// Cosine similarity of two equal-length vectors (0 if lengths differ or either is zero).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for i in 0..a.len() {
        dot += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

/// Reciprocal-rank fusion of several ranked index lists into one ranking (best first). A document's
/// score is `Σ 1/(k + rank)` across the lists it appears in — the standard way to combine lexical and
/// semantic rankings without tuning a weight. `k` dampens the influence of low ranks (60 is typical).
pub fn rrf_fuse(lists: &[&[usize]], k: f64) -> Vec<usize> {
    let mut score: HashMap<usize, f64> = HashMap::new();
    for list in lists {
        for (rank, &idx) in list.iter().enumerate() {
            *score.entry(idx).or_default() += 1.0 / (k + rank as f64 + 1.0);
        }
    }
    let mut v: Vec<(usize, f64)> = score.into_iter().collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.into_iter().map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_rrf() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert_eq!(cosine(&[1.0], &[1.0, 2.0]), 0.0); // mismatched length

        // Doc 2 is top of the semantic list and near-top lexical → fuses to first.
        let lex = [0usize, 2, 5];
        let sem = [2usize, 9, 0];
        let fused = rrf_fuse(&[&lex, &sem], 60.0);
        assert_eq!(fused[0], 2, "fused winner: {fused:?}");
        assert!(fused.contains(&9) && fused.contains(&5));
    }

    #[test]
    fn ranks_matches_with_title_boost_excludes_nonmatches() {
        let docs = [
            Doc {
                title: "Refund policy",
                body: "how to get a refund for an order",
            },
            Doc {
                title: "Shipping times",
                body: "delivery and tracking",
            },
            Doc {
                title: "Account settings",
                body: "a refund is mentioned once here",
            },
        ];
        let ranked = bm25_rank("refund", &docs);
        assert!(!ranked.is_empty());
        assert_eq!(ranked[0].0, 0, "title+body match ranks first");
        assert!(
            ranked.iter().any(|(i, _)| *i == 2),
            "body-only match included"
        );
        assert!(
            ranked.iter().all(|(i, _)| *i != 1),
            "non-matching doc excluded"
        );
    }

    #[test]
    fn empty_query_or_no_match_yields_nothing() {
        let docs = [Doc {
            title: "hello",
            body: "world",
        }];
        assert!(bm25_rank("", &docs).is_empty());
        assert!(bm25_rank("nonexistentterm", &docs).is_empty());
    }
}
