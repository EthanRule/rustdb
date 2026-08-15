//! Text analysis used by the `match` family of queries.
//!
//! The analyzer is deliberately simple: lowercase, split on anything that is
//! not alphanumeric, and drop empty tokens.

use crate::document::types::Value;

/// Split a string into lowercase alphanumeric tokens
pub fn tokenize(input: &str) -> Vec<String> {
    input
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_lowercase())
        .collect()
}

/// Tokenize a document value. Arrays are flattened so that a `match` query
/// works against multi-valued fields.
pub fn tokenize_value(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => tokenize(text),
        Value::Array(values) => values.iter().flat_map(tokenize_value).collect(),
        Value::Null => Vec::new(),
        other => tokenize(&other.to_string()),
    }
}

/// Score a set of query tokens against a field's tokens.
///
/// Returns `None` when the field does not match. The score rewards repeated
/// occurrences (term frequency) and shorter fields (length normalization),
/// which is a small-scale stand-in for a real BM25 implementation.
pub fn score(query_tokens: &[String], field_tokens: &[String], require_all: bool) -> Option<f64> {
    if query_tokens.is_empty() || field_tokens.is_empty() {
        return None;
    }

    let mut score = 0.0;
    let mut matched = 0usize;

    for query_token in query_tokens {
        let frequency = field_tokens
            .iter()
            .filter(|field_token| *field_token == query_token)
            .count();

        if frequency > 0 {
            matched += 1;
            score += 1.0 + (frequency as f64).ln();
        }
    }

    if matched == 0 || (require_all && matched < query_tokens.len()) {
        return None;
    }

    Some(score / (field_tokens.len() as f64).sqrt())
}

/// Whether `phrase` occurs in `field_tokens` as a consecutive run of tokens
pub fn contains_phrase(field_tokens: &[String], phrase: &[String]) -> bool {
    if phrase.is_empty() || phrase.len() > field_tokens.len() {
        return false;
    }

    field_tokens
        .windows(phrase.len())
        .any(|window| window == phrase)
}
