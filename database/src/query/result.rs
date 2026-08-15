//! Search results, shaped like an Elasticsearch response.

use crate::Document;
use crate::document::types::Value;
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;

/// One matched document
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub id: Option<String>,
    pub score: Option<f64>,
    pub document: Document,
}

impl Hit {
    pub fn to_json_value(&self) -> Json {
        let mut hit = Map::new();
        if let Some(id) = &self.id {
            hit.insert("_id".to_string(), Json::String(id.clone()));
        }
        hit.insert(
            "_score".to_string(),
            self.score
                .and_then(serde_json::Number::from_f64)
                .map(Json::Number)
                .unwrap_or(Json::Null),
        );
        hit.insert("_source".to_string(), document_to_json(&self.document));
        Json::Object(hit)
    }
}

/// The outcome of running a [`crate::query::QueryRequest`]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryResult {
    /// Number of documents matching the query, before pagination
    pub total: usize,
    pub max_score: Option<f64>,
    pub hits: Vec<Hit>,
    pub aggregations: BTreeMap<String, AggResult>,
}

impl QueryResult {
    /// The matched documents, without hit metadata
    pub fn documents(&self) -> Vec<&Document> {
        self.hits.iter().map(|hit| &hit.document).collect()
    }

    pub fn to_json_value(&self) -> Json {
        let mut response = Map::new();
        response.insert(
            "hits".to_string(),
            json!({
                "total": { "value": self.total, "relation": "eq" },
                "max_score": self
                    .max_score
                    .and_then(serde_json::Number::from_f64)
                    .map(Json::Number)
                    .unwrap_or(Json::Null),
                "hits": self.hits.iter().map(Hit::to_json_value).collect::<Vec<Json>>(),
            }),
        );

        if !self.aggregations.is_empty() {
            response.insert(
                "aggregations".to_string(),
                Json::Object(
                    self.aggregations
                        .iter()
                        .map(|(name, result)| (name.clone(), result.to_json_value()))
                        .collect(),
                ),
            );
        }

        Json::Object(response)
    }

    pub fn to_json_string(&self) -> String {
        serde_json::to_string_pretty(&self.to_json_value()).unwrap_or_else(|_| "{}".to_string())
    }
}

/// The result of a single named aggregation
#[derive(Debug, Clone, PartialEq)]
pub enum AggResult {
    /// `avg`, `sum`, `min`, `max` — `None` when no document had the field
    Value(Option<f64>),
    /// `value_count`
    Count(u64),
    /// `stats`
    Stats(StatsResult),
    /// `terms`
    Terms(Vec<TermsBucket>),
    /// `range`
    Range(Vec<RangeBucket>),
}

impl AggResult {
    pub fn to_json_value(&self) -> Json {
        match self {
            AggResult::Value(value) => json!({ "value": number_or_null(*value) }),
            AggResult::Count(count) => json!({ "value": count }),
            AggResult::Stats(stats) => json!({
                "count": stats.count,
                "min": number_or_null(stats.min),
                "max": number_or_null(stats.max),
                "avg": number_or_null(stats.avg),
                "sum": number_or_null(Some(stats.sum)),
            }),
            AggResult::Terms(buckets) => json!({
                "buckets": buckets
                    .iter()
                    .map(|bucket| json!({
                        "key": bucket.key.to_json_value(),
                        "doc_count": bucket.doc_count,
                    }))
                    .collect::<Vec<Json>>(),
            }),
            AggResult::Range(buckets) => json!({
                "buckets": buckets
                    .iter()
                    .map(|bucket| {
                        let mut entry = Map::new();
                        entry.insert("key".to_string(), Json::String(bucket.key.clone()));
                        if let Some(from) = bucket.from {
                            entry.insert("from".to_string(), json!(from));
                        }
                        if let Some(to) = bucket.to {
                            entry.insert("to".to_string(), json!(to));
                        }
                        entry.insert("doc_count".to_string(), json!(bucket.doc_count));
                        Json::Object(entry)
                    })
                    .collect::<Vec<Json>>(),
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StatsResult {
    pub count: u64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub avg: Option<f64>,
    pub sum: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermsBucket {
    pub key: Value,
    pub doc_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RangeBucket {
    pub key: String,
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub doc_count: usize,
}

fn number_or_null(value: Option<f64>) -> Json {
    value
        .and_then(serde_json::Number::from_f64)
        .map(Json::Number)
        .unwrap_or(Json::Null)
}

/// Render a document's fields as a JSON object
pub fn document_to_json(document: &Document) -> Json {
    Json::Object(
        document
            .iter()
            .map(|(field, value)| (field.clone(), value.to_json_value()))
            .collect(),
    )
}
