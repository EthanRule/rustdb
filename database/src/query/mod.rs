//! Elasticsearch-style Query DSL.
//!
//! Queries are plain JSON, exactly like Elasticsearch:
//!
//! ```json
//! {
//!   "query": {
//!     "bool": {
//!       "must": [
//!         { "term": { "status": "active" } },
//!         { "range": { "age": { "gte": 18, "lte": 65 } } }
//!       ]
//!     }
//!   },
//!   "sort": [{ "age": "desc" }],
//!   "from": 0,
//!   "size": 10
//! }
//! ```
//!
//! This module holds the AST plus the JSON -> AST parsing. Evaluation lives in
//! [`evaluator`], execution in [`executor`] and aggregations in [`aggregator`].

pub mod aggregator;
pub mod evaluator;
pub mod executor;
pub mod result;
pub mod text;

use crate::document::types::Value;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::fmt;

/// Error returned when a query document is not valid Query DSL
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryParseError {
    message: String,
}

impl QueryParseError {
    pub fn new<S: Into<String>>(message: S) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for QueryParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid query: {}", self.message)
    }
}

impl std::error::Error for QueryParseError {}

impl From<serde_json::Error> for QueryParseError {
    fn from(err: serde_json::Error) -> Self {
        Self::new(format!("malformed JSON: {}", err))
    }
}

type ParseResult<T> = Result<T, QueryParseError>;

/// A complete search request: the query itself plus sorting, pagination,
/// source filtering and aggregations
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryRequest {
    pub query: Option<Query>,
    pub from: Option<usize>,
    pub size: Option<usize>,
    pub sort: Vec<SortClause>,
    pub source: Option<SourceFilter>,
    pub aggs: BTreeMap<String, Aggregation>,
}

impl QueryRequest {
    pub fn from_json(input: &str) -> ParseResult<Self> {
        let json: Json = serde_json::from_str(input)?;
        Self::from_json_value(&json)
    }

    pub fn from_json_value(json: &Json) -> ParseResult<Self> {
        let object = json
            .as_object()
            .ok_or_else(|| QueryParseError::new("search request must be a JSON object"))?;

        let mut request = QueryRequest::default();

        for (key, value) in object {
            match key.as_str() {
                "query" => request.query = Some(Query::from_json_value(value)?),
                "from" => request.from = Some(parse_usize(value, "from")?),
                "size" => request.size = Some(parse_usize(value, "size")?),
                "sort" => request.sort = parse_sort(value)?,
                "_source" => request.source = Some(SourceFilter::from_json_value(value)?),
                "aggs" | "aggregations" => request.aggs = parse_aggs(value)?,
                other => {
                    return Err(QueryParseError::new(format!(
                        "unsupported search request field `{}`",
                        other
                    )));
                }
            }
        }

        Ok(request)
    }

    /// The query to run, defaulting to `match_all` when none was supplied
    pub fn query(&self) -> Query {
        self.query.clone().unwrap_or(Query::MatchAll)
    }
}

/// How the tokens of a `match` query combine
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Operator {
    #[default]
    Or,
    And,
}

/// A single leaf or compound query clause
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    MatchAll,
    Term {
        field: String,
        value: Value,
    },
    Terms {
        field: String,
        values: Vec<Value>,
    },
    Range {
        field: String,
        gte: Option<Value>,
        gt: Option<Value>,
        lte: Option<Value>,
        lt: Option<Value>,
    },
    Match {
        field: String,
        query: String,
        operator: Operator,
    },
    MatchPhrase {
        field: String,
        query: String,
    },
    MultiMatch {
        fields: Vec<String>,
        query: String,
        operator: Operator,
    },
    Prefix {
        field: String,
        value: String,
    },
    Exists {
        field: String,
    },
    Bool(BoolQuery),
}

/// The `bool` compound query
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoolQuery {
    pub must: Vec<Query>,
    pub filter: Vec<Query>,
    pub should: Vec<Query>,
    pub must_not: Vec<Query>,
    pub minimum_should_match: Option<usize>,
}

impl Query {
    pub fn from_json(input: &str) -> ParseResult<Self> {
        let json: Json = serde_json::from_str(input)?;
        Self::from_json_value(&json)
    }

    pub fn from_json_value(json: &Json) -> ParseResult<Self> {
        let (name, body) = single_entry(json, "query")?;

        match name {
            "match_all" => Ok(Query::MatchAll),
            "term" => {
                let (field, spec) = single_entry(body, "term")?;
                let value = match spec {
                    Json::Object(map) => map.get("value").ok_or_else(|| {
                        QueryParseError::new("term query object requires a `value` field")
                    })?,
                    scalar => scalar,
                };
                Ok(Query::Term {
                    field: field.to_string(),
                    value: json_to_value(value),
                })
            }
            "terms" => {
                let (field, spec) = single_entry(body, "terms")?;
                let values = spec.as_array().ok_or_else(|| {
                    QueryParseError::new("terms query requires an array of values")
                })?;
                Ok(Query::Terms {
                    field: field.to_string(),
                    values: values.iter().map(json_to_value).collect(),
                })
            }
            "range" => {
                let (field, spec) = single_entry(body, "range")?;
                let bounds = spec.as_object().ok_or_else(|| {
                    QueryParseError::new("range query requires an object of bounds")
                })?;

                let mut query = Query::Range {
                    field: field.to_string(),
                    gte: None,
                    gt: None,
                    lte: None,
                    lt: None,
                };

                if let Query::Range {
                    ref mut gte,
                    ref mut gt,
                    ref mut lte,
                    ref mut lt,
                    ..
                } = query
                {
                    for (bound, value) in bounds {
                        match bound.as_str() {
                            "gte" | "from" => *gte = Some(json_to_value(value)),
                            "gt" => *gt = Some(json_to_value(value)),
                            "lte" | "to" => *lte = Some(json_to_value(value)),
                            "lt" => *lt = Some(json_to_value(value)),
                            "boost" => {}
                            other => {
                                return Err(QueryParseError::new(format!(
                                    "unsupported range bound `{}`",
                                    other
                                )));
                            }
                        }
                    }
                }

                Ok(query)
            }
            "match" | "match_phrase" => {
                let (field, spec) = single_entry(body, name)?;
                let (text, operator) = parse_match_spec(spec, name)?;
                if name == "match" {
                    Ok(Query::Match {
                        field: field.to_string(),
                        query: text,
                        operator,
                    })
                } else {
                    Ok(Query::MatchPhrase {
                        field: field.to_string(),
                        query: text,
                    })
                }
            }
            "multi_match" => {
                let spec = body.as_object().ok_or_else(|| {
                    QueryParseError::new("multi_match query requires an object body")
                })?;
                let text = spec
                    .get("query")
                    .and_then(Json::as_str)
                    .ok_or_else(|| {
                        QueryParseError::new("multi_match query requires a string `query`")
                    })?
                    .to_string();
                let fields = spec
                    .get("fields")
                    .and_then(Json::as_array)
                    .ok_or_else(|| {
                        QueryParseError::new("multi_match query requires a `fields` array")
                    })?
                    .iter()
                    .map(|field| {
                        field.as_str().map(str::to_string).ok_or_else(|| {
                            QueryParseError::new("multi_match `fields` must contain strings")
                        })
                    })
                    .collect::<ParseResult<Vec<String>>>()?;
                let operator = match spec.get("operator") {
                    Some(value) => parse_operator(value)?,
                    None => Operator::default(),
                };

                Ok(Query::MultiMatch {
                    fields,
                    query: text,
                    operator,
                })
            }
            "prefix" => {
                let (field, spec) = single_entry(body, "prefix")?;
                let value = match spec {
                    Json::Object(map) => map.get("value").ok_or_else(|| {
                        QueryParseError::new("prefix query object requires a `value` field")
                    })?,
                    scalar => scalar,
                };
                let value = value
                    .as_str()
                    .ok_or_else(|| QueryParseError::new("prefix query requires a string value"))?;
                Ok(Query::Prefix {
                    field: field.to_string(),
                    value: value.to_string(),
                })
            }
            "exists" => {
                let field = body
                    .as_object()
                    .and_then(|spec| spec.get("field"))
                    .and_then(Json::as_str)
                    .ok_or_else(|| {
                        QueryParseError::new("exists query requires a `field` string")
                    })?;
                Ok(Query::Exists {
                    field: field.to_string(),
                })
            }
            "bool" => {
                let spec = body
                    .as_object()
                    .ok_or_else(|| QueryParseError::new("bool query requires an object body"))?;
                let mut bool_query = BoolQuery::default();

                for (clause, value) in spec {
                    match clause.as_str() {
                        "must" => bool_query.must = parse_clauses(value)?,
                        "filter" => bool_query.filter = parse_clauses(value)?,
                        "should" => bool_query.should = parse_clauses(value)?,
                        "must_not" => bool_query.must_not = parse_clauses(value)?,
                        "minimum_should_match" => {
                            bool_query.minimum_should_match =
                                Some(parse_usize(value, "minimum_should_match")?);
                        }
                        other => {
                            return Err(QueryParseError::new(format!(
                                "unsupported bool clause `{}`",
                                other
                            )));
                        }
                    }
                }

                Ok(Query::Bool(bool_query))
            }
            other => Err(QueryParseError::new(format!(
                "unsupported query type `{}`",
                other
            ))),
        }
    }
}

/// Sort direction
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

/// A single sort key. `_score` sorts by relevance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortClause {
    pub field: String,
    pub order: SortOrder,
}

impl SortClause {
    pub const SCORE_FIELD: &'static str = "_score";

    pub fn is_score(&self) -> bool {
        self.field == Self::SCORE_FIELD
    }

    fn from_json_value(json: &Json) -> ParseResult<Self> {
        match json {
            Json::String(field) => Ok(SortClause {
                field: field.clone(),
                order: if field == Self::SCORE_FIELD {
                    SortOrder::Desc
                } else {
                    SortOrder::Asc
                },
            }),
            Json::Object(_) => {
                let (field, spec) = single_entry(json, "sort")?;
                let order = match spec {
                    Json::String(order) => parse_order(order)?,
                    Json::Object(map) => match map.get("order") {
                        Some(Json::String(order)) => parse_order(order)?,
                        Some(_) => {
                            return Err(QueryParseError::new("sort `order` must be a string"));
                        }
                        None => SortOrder::default(),
                    },
                    _ => {
                        return Err(QueryParseError::new(
                            "sort clause must be a string or an object",
                        ));
                    }
                };
                Ok(SortClause {
                    field: field.to_string(),
                    order,
                })
            }
            _ => Err(QueryParseError::new(
                "sort entries must be strings or objects",
            )),
        }
    }
}

/// `_source` filtering: which fields to include in returned documents
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFilter {
    pub enabled: bool,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
}

impl Default for SourceFilter {
    fn default() -> Self {
        Self {
            enabled: true,
            includes: Vec::new(),
            excludes: Vec::new(),
        }
    }
}

impl SourceFilter {
    fn from_json_value(json: &Json) -> ParseResult<Self> {
        match json {
            Json::Bool(enabled) => Ok(SourceFilter {
                enabled: *enabled,
                ..SourceFilter::default()
            }),
            Json::String(field) => Ok(SourceFilter {
                includes: vec![field.clone()],
                ..SourceFilter::default()
            }),
            Json::Array(_) => Ok(SourceFilter {
                includes: parse_string_array(json, "_source")?,
                ..SourceFilter::default()
            }),
            Json::Object(spec) => {
                let mut filter = SourceFilter::default();
                for (key, value) in spec {
                    match key.as_str() {
                        "includes" | "include" => {
                            filter.includes = parse_string_array(value, "_source.includes")?;
                        }
                        "excludes" | "exclude" => {
                            filter.excludes = parse_string_array(value, "_source.excludes")?;
                        }
                        "enabled" => {
                            filter.enabled = value.as_bool().ok_or_else(|| {
                                QueryParseError::new("`_source.enabled` must be a boolean")
                            })?;
                        }
                        other => {
                            return Err(QueryParseError::new(format!(
                                "unsupported `_source` option `{}`",
                                other
                            )));
                        }
                    }
                }
                Ok(filter)
            }
            _ => Err(QueryParseError::new(
                "`_source` must be a boolean, string, array or object",
            )),
        }
    }

    /// Whether a top-level field survives this filter. A dotted include such
    /// as `address.city` keeps the whole `address` field.
    pub fn keeps(&self, field: &str) -> bool {
        if !self.enabled {
            return false;
        }
        if self.excludes.iter().any(|excluded| excluded == field) {
            return false;
        }
        self.includes.is_empty()
            || self
                .includes
                .iter()
                .any(|included| included == field || included.starts_with(&format!("{}.", field)))
    }
}

/// A named aggregation over the documents matched by the query
#[derive(Debug, Clone, PartialEq)]
pub enum Aggregation {
    ValueCount {
        field: String,
    },
    Avg {
        field: String,
    },
    Sum {
        field: String,
    },
    Min {
        field: String,
    },
    Max {
        field: String,
    },
    Stats {
        field: String,
    },
    Terms {
        field: String,
        size: usize,
    },
    Range {
        field: String,
        ranges: Vec<RangeBucketSpec>,
    },
}

/// One bucket of a `range` aggregation. Bounds are half-open: `[from, to)`.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeBucketSpec {
    pub key: Option<String>,
    pub from: Option<f64>,
    pub to: Option<f64>,
}

impl RangeBucketSpec {
    /// The bucket label, matching Elasticsearch's `from-to` convention
    pub fn label(&self) -> String {
        if let Some(key) = &self.key {
            return key.clone();
        }
        match (self.from, self.to) {
            (Some(from), Some(to)) => format!("{}-{}", from, to),
            (Some(from), None) => format!("{}-*", from),
            (None, Some(to)) => format!("*-{}", to),
            (None, None) => "*-*".to_string(),
        }
    }
}

const DEFAULT_TERMS_AGG_SIZE: usize = 10;

impl Aggregation {
    fn from_json_value(json: &Json) -> ParseResult<Self> {
        let (name, body) = single_entry(json, "aggregation")?;

        match name {
            "value_count" => Ok(Aggregation::ValueCount {
                field: parse_agg_field(body, name)?,
            }),
            "avg" => Ok(Aggregation::Avg {
                field: parse_agg_field(body, name)?,
            }),
            "sum" => Ok(Aggregation::Sum {
                field: parse_agg_field(body, name)?,
            }),
            "min" => Ok(Aggregation::Min {
                field: parse_agg_field(body, name)?,
            }),
            "max" => Ok(Aggregation::Max {
                field: parse_agg_field(body, name)?,
            }),
            "stats" => Ok(Aggregation::Stats {
                field: parse_agg_field(body, name)?,
            }),
            "terms" => {
                let field = parse_agg_field(body, name)?;
                let size = match body.as_object().and_then(|spec| spec.get("size")) {
                    Some(value) => parse_usize(value, "terms aggregation size")?,
                    None => DEFAULT_TERMS_AGG_SIZE,
                };
                Ok(Aggregation::Terms { field, size })
            }
            "range" => {
                let field = parse_agg_field(body, name)?;
                let ranges = body
                    .as_object()
                    .and_then(|spec| spec.get("ranges"))
                    .and_then(Json::as_array)
                    .ok_or_else(|| {
                        QueryParseError::new("range aggregation requires a `ranges` array")
                    })?
                    .iter()
                    .map(parse_range_bucket)
                    .collect::<ParseResult<Vec<RangeBucketSpec>>>()?;
                Ok(Aggregation::Range { field, ranges })
            }
            other => Err(QueryParseError::new(format!(
                "unsupported aggregation type `{}`",
                other
            ))),
        }
    }

    /// The document field this aggregation reads
    pub fn field(&self) -> &str {
        match self {
            Aggregation::ValueCount { field }
            | Aggregation::Avg { field }
            | Aggregation::Sum { field }
            | Aggregation::Min { field }
            | Aggregation::Max { field }
            | Aggregation::Stats { field }
            | Aggregation::Terms { field, .. }
            | Aggregation::Range { field, .. } => field,
        }
    }
}

/// Convert a JSON value into a document `Value`, keeping integer width
fn json_to_value(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(number) => {
            if let Some(int) = number.as_i64() {
                match i32::try_from(int) {
                    Ok(narrow) => Value::I32(narrow),
                    Err(_) => Value::I64(int),
                }
            } else if let Some(float) = number.as_f64() {
                Value::F64(float)
            } else {
                Value::Null
            }
        }
        Json::String(string) => Value::String(string.clone()),
        Json::Array(array) => Value::Array(array.iter().map(json_to_value).collect()),
        Json::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), json_to_value(value)))
                .collect(),
        ),
    }
}

/// Pull the single `{ key: body }` entry out of a JSON object
fn single_entry<'j>(json: &'j Json, context: &str) -> ParseResult<(&'j str, &'j Json)> {
    let object = json
        .as_object()
        .ok_or_else(|| QueryParseError::new(format!("{} must be a JSON object", context)))?;

    let mut entries = object.iter();
    let (key, value) = entries
        .next()
        .ok_or_else(|| QueryParseError::new(format!("{} object is empty", context)))?;

    if entries.next().is_some() {
        return Err(QueryParseError::new(format!(
            "{} object must contain exactly one key",
            context
        )));
    }

    Ok((key.as_str(), value))
}

fn parse_clauses(json: &Json) -> ParseResult<Vec<Query>> {
    match json {
        Json::Array(clauses) => clauses.iter().map(Query::from_json_value).collect(),
        single => Ok(vec![Query::from_json_value(single)?]),
    }
}

fn parse_sort(json: &Json) -> ParseResult<Vec<SortClause>> {
    match json {
        Json::Array(clauses) => clauses.iter().map(SortClause::from_json_value).collect(),
        single => Ok(vec![SortClause::from_json_value(single)?]),
    }
}

fn parse_aggs(json: &Json) -> ParseResult<BTreeMap<String, Aggregation>> {
    let object = json
        .as_object()
        .ok_or_else(|| QueryParseError::new("`aggs` must be a JSON object"))?;

    object
        .iter()
        .map(|(name, spec)| Ok((name.clone(), Aggregation::from_json_value(spec)?)))
        .collect()
}

fn parse_match_spec(json: &Json, context: &str) -> ParseResult<(String, Operator)> {
    match json {
        Json::String(text) => Ok((text.clone(), Operator::default())),
        Json::Object(spec) => {
            let text = spec
                .get("query")
                .and_then(Json::as_str)
                .ok_or_else(|| {
                    QueryParseError::new(format!("{} query requires a string `query`", context))
                })?
                .to_string();
            let operator = match spec.get("operator") {
                Some(value) => parse_operator(value)?,
                None => Operator::default(),
            };
            Ok((text, operator))
        }
        other => Ok((
            other
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| other.to_string()),
            Operator::default(),
        )),
    }
}

fn parse_operator(json: &Json) -> ParseResult<Operator> {
    match json.as_str() {
        Some(operator) if operator.eq_ignore_ascii_case("and") => Ok(Operator::And),
        Some(operator) if operator.eq_ignore_ascii_case("or") => Ok(Operator::Or),
        _ => Err(QueryParseError::new("`operator` must be \"and\" or \"or\"")),
    }
}

fn parse_order(order: &str) -> ParseResult<SortOrder> {
    match order {
        order if order.eq_ignore_ascii_case("asc") => Ok(SortOrder::Asc),
        order if order.eq_ignore_ascii_case("desc") => Ok(SortOrder::Desc),
        other => Err(QueryParseError::new(format!(
            "sort order must be \"asc\" or \"desc\", found `{}`",
            other
        ))),
    }
}

fn parse_usize(json: &Json, context: &str) -> ParseResult<usize> {
    json.as_u64().map(|value| value as usize).ok_or_else(|| {
        QueryParseError::new(format!("`{}` must be a non-negative integer", context))
    })
}

fn parse_string_array(json: &Json, context: &str) -> ParseResult<Vec<String>> {
    match json {
        Json::String(single) => Ok(vec![single.clone()]),
        Json::Array(values) => values
            .iter()
            .map(|value| {
                value.as_str().map(str::to_string).ok_or_else(|| {
                    QueryParseError::new(format!("`{}` must contain strings", context))
                })
            })
            .collect(),
        _ => Err(QueryParseError::new(format!(
            "`{}` must be a string or an array of strings",
            context
        ))),
    }
}

fn parse_agg_field(json: &Json, context: &str) -> ParseResult<String> {
    json.as_object()
        .and_then(|spec| spec.get("field"))
        .and_then(Json::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            QueryParseError::new(format!("{} aggregation requires a `field` string", context))
        })
}

fn parse_range_bucket(json: &Json) -> ParseResult<RangeBucketSpec> {
    let spec = json
        .as_object()
        .ok_or_else(|| QueryParseError::new("range aggregation buckets must be objects"))?;

    Ok(RangeBucketSpec {
        key: spec.get("key").and_then(Json::as_str).map(str::to_string),
        from: spec.get("from").and_then(Json::as_f64),
        to: spec.get("to").and_then(Json::as_f64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bool_query_with_term_and_range() {
        let request = QueryRequest::from_json(
            r#"{
                "query": {
                    "bool": {
                        "must": [
                            { "term": { "status": "active" } },
                            { "range": { "age": { "gte": 18, "lt": 65 } } }
                        ],
                        "must_not": { "exists": { "field": "deleted_at" } }
                    }
                },
                "sort": [{ "age": "desc" }],
                "from": 0,
                "size": 5
            }"#,
        )
        .expect("query should parse");

        assert_eq!(request.from, Some(0));
        assert_eq!(request.size, Some(5));
        assert_eq!(
            request.sort,
            vec![SortClause {
                field: "age".to_string(),
                order: SortOrder::Desc
            }]
        );

        let Some(Query::Bool(bool_query)) = request.query else {
            panic!("expected a bool query");
        };

        assert_eq!(
            bool_query.must[0],
            Query::Term {
                field: "status".to_string(),
                value: Value::String("active".to_string())
            }
        );
        assert_eq!(
            bool_query.must[1],
            Query::Range {
                field: "age".to_string(),
                gte: Some(Value::I32(18)),
                gt: None,
                lte: None,
                lt: Some(Value::I32(65)),
            }
        );
        assert_eq!(
            bool_query.must_not,
            vec![Query::Exists {
                field: "deleted_at".to_string()
            }]
        );
    }

    #[test]
    fn parses_every_leaf_query_type() {
        let cases = [
            (r#"{"match_all": {}}"#, Query::MatchAll),
            (
                r#"{"term": {"status": {"value": "active"}}}"#,
                Query::Term {
                    field: "status".to_string(),
                    value: Value::String("active".to_string()),
                },
            ),
            (
                r#"{"terms": {"status": ["active", "pending"]}}"#,
                Query::Terms {
                    field: "status".to_string(),
                    values: vec![
                        Value::String("active".to_string()),
                        Value::String("pending".to_string()),
                    ],
                },
            ),
            (
                r#"{"match": {"body": {"query": "quick fox", "operator": "and"}}}"#,
                Query::Match {
                    field: "body".to_string(),
                    query: "quick fox".to_string(),
                    operator: Operator::And,
                },
            ),
            (
                r#"{"match_phrase": {"body": "quick fox"}}"#,
                Query::MatchPhrase {
                    field: "body".to_string(),
                    query: "quick fox".to_string(),
                },
            ),
            (
                r#"{"multi_match": {"query": "fox", "fields": ["title", "body"]}}"#,
                Query::MultiMatch {
                    fields: vec!["title".to_string(), "body".to_string()],
                    query: "fox".to_string(),
                    operator: Operator::Or,
                },
            ),
            (
                r#"{"prefix": {"name": "al"}}"#,
                Query::Prefix {
                    field: "name".to_string(),
                    value: "al".to_string(),
                },
            ),
        ];

        for (json, expected) in cases {
            assert_eq!(Query::from_json(json).expect(json), expected);
        }
    }

    #[test]
    fn parses_large_integers_without_truncation() {
        let query = Query::from_json(r#"{"term": {"ts": 9000000000}}"#).unwrap();
        assert_eq!(
            query,
            Query::Term {
                field: "ts".to_string(),
                value: Value::I64(9_000_000_000)
            }
        );
    }

    #[test]
    fn parses_source_filter_forms() {
        let disabled = SourceFilter::from_json_value(&serde_json::json!(false)).unwrap();
        assert!(!disabled.keeps("name"));

        let includes = SourceFilter::from_json_value(&serde_json::json!(["name", "age"])).unwrap();
        assert!(includes.keeps("name"));
        assert!(!includes.keeps("email"));

        let excludes =
            SourceFilter::from_json_value(&serde_json::json!({"excludes": ["secret"]})).unwrap();
        assert!(excludes.keeps("name"));
        assert!(!excludes.keeps("secret"));
    }

    #[test]
    fn parses_aggregations() {
        let request = QueryRequest::from_json(
            r#"{
                "aggs": {
                    "by_status": { "terms": { "field": "status", "size": 3 } },
                    "avg_age": { "avg": { "field": "age" } },
                    "age_ranges": {
                        "range": {
                            "field": "age",
                            "ranges": [{ "to": 30 }, { "from": 30, "to": 50 }]
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            request.aggs.get("by_status"),
            Some(&Aggregation::Terms {
                field: "status".to_string(),
                size: 3
            })
        );
        assert_eq!(
            request.aggs.get("avg_age"),
            Some(&Aggregation::Avg {
                field: "age".to_string()
            })
        );
        let Some(Aggregation::Range { ranges, .. }) = request.aggs.get("age_ranges") else {
            panic!("expected a range aggregation");
        };
        assert_eq!(ranges.len(), 2);
        assert_eq!(ranges[0].label(), "*-30");
        assert_eq!(ranges[1].label(), "30-50");
    }

    #[test]
    fn rejects_unknown_constructs() {
        assert!(QueryRequest::from_json(r#"{"quary": {}}"#).is_err());
        assert!(Query::from_json(r#"{"fuzzy": {"name": "alice"}}"#).is_err());
        assert!(Query::from_json(r#"{"term": {"a": 1, "b": 2}}"#).is_err());
        assert!(Query::from_json(r#"{"range": {"age": {"between": 3}}}"#).is_err());
        assert!(QueryRequest::from_json("not json").is_err());
    }

    #[test]
    fn empty_request_defaults_to_match_all() {
        let request = QueryRequest::from_json("{}").unwrap();
        assert_eq!(request.query(), Query::MatchAll);
    }
}
