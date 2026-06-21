//! Vector similarity search.
//!
//! Brute-force cosine similarity. This is genuinely fast for tens of thousands
//! of vectors; when the catalog grows past that, replace `top_k` with an ANN
//! index (HNSW / `usearch`) behind the same signature.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ScoredId {
    pub id: i64,
    pub score: f32,
}

/// Return the `k` items most similar to `query`, highest score first.
pub fn top_k(query: &[f32], items: &[(i64, Vec<f32>)], k: usize) -> Vec<ScoredId> {
    let q_norm = norm(query);
    let mut scored: Vec<ScoredId> = items
        .iter()
        .map(|(id, v)| ScoredId {
            id: *id,
            score: cosine(query, v, q_norm),
        })
        .collect();
    scored.sort_by(|a, b| b.score.total_cmp(&a.score));
    scored.truncate(k);
    scored
}

fn norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn cosine(a: &[f32], b: &[f32], a_norm: f32) -> f32 {
    if a.len() != b.len() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let b_norm = norm(b);
    if a_norm == 0.0 || b_norm == 0.0 {
        0.0
    } else {
        dot / (a_norm * b_norm)
    }
}
