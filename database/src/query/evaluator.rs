//! Predicate evaluation: does a document match a query, and how well?

use crate::Document;
use crate::document::types::Value;
use crate::query::text;
use crate::query::{BoolQuery, Operator, Query};
use chrono::{DateTime, Utc};
use std::cmp::Ordering;

/// The `_id` pseudo-field, so queries can target a document's ObjectId
pub const ID_FIELD: &str = "_id";

/// Whether a document satisfies a query
pub fn matches(query: &Query, document: &Document) -> bool {
    evaluate(query, document).is_some()
}

/// Evaluate a query against a document, returning the relevance score when it
/// matches. Non-textual queries contribute a constant score of 1.0, mirroring
/// Elasticsearch's behaviour for filter-style clauses.
pub fn evaluate(query: &Query, document: &Document) -> Option<f64> {
    match query {
        Query::MatchAll => Some(1.0),

        Query::Term { field, value } => field_values(document, field)
            .iter()
            .any(|candidate| values_equal(candidate, value))
            .then_some(1.0),

        Query::Terms { field, values } => {
            let candidates = field_values(document, field);
            values
                .iter()
                .any(|value| {
                    candidates
                        .iter()
                        .any(|candidate| values_equal(candidate, value))
                })
                .then_some(1.0)
        }

        Query::Range {
            field,
            gte,
            gt,
            lte,
            lt,
        } => field_values(document, field)
            .iter()
            .any(|candidate| {
                in_range(
                    candidate,
                    gte.as_ref(),
                    gt.as_ref(),
                    lte.as_ref(),
                    lt.as_ref(),
                )
            })
            .then_some(1.0),

        Query::Match {
            field,
            query: text_query,
            operator,
        } => score_match(document, field, text_query, *operator),

        Query::MatchPhrase {
            field,
            query: phrase,
        } => {
            let phrase_tokens = text::tokenize(phrase);
            field_values(document, field)
                .iter()
                .filter_map(|candidate| {
                    let field_tokens = text::tokenize_value(candidate);
                    text::contains_phrase(&field_tokens, &phrase_tokens)
                        .then(|| text::score(&phrase_tokens, &field_tokens, true).unwrap_or(1.0))
                })
                .fold(None, max_score)
        }

        Query::MultiMatch {
            fields,
            query: text_query,
            operator,
        } => fields
            .iter()
            .filter_map(|field| score_match(document, field, text_query, *operator))
            .fold(None, max_score),

        Query::Prefix { field, value } => field_values(document, field)
            .iter()
            .any(|candidate| {
                candidate
                    .to_str()
                    .is_some_and(|text| text.to_lowercase().starts_with(&value.to_lowercase()))
            })
            .then_some(1.0),

        Query::Exists { field } => (!field_values(document, field).is_empty()).then_some(1.0),

        Query::Bool(bool_query) => evaluate_bool(bool_query, document),
    }
}

fn evaluate_bool(bool_query: &BoolQuery, document: &Document) -> Option<f64> {
    let mut score = 0.0;

    for clause in &bool_query.must {
        score += evaluate(clause, document)?;
    }

    for clause in &bool_query.filter {
        evaluate(clause, document)?;
    }

    for clause in &bool_query.must_not {
        if matches(clause, document) {
            return None;
        }
    }

    let mut matched_should = 0usize;
    for clause in &bool_query.should {
        if let Some(clause_score) = evaluate(clause, document) {
            matched_should += 1;
            score += clause_score;
        }
    }

    // `should` is only required when the query has nothing else to match on
    let required_should = bool_query.minimum_should_match.unwrap_or({
        if bool_query.must.is_empty()
            && bool_query.filter.is_empty()
            && !bool_query.should.is_empty()
        {
            1
        } else {
            0
        }
    });

    if matched_should < required_should {
        return None;
    }

    Some(score)
}

fn score_match(
    document: &Document,
    field: &str,
    query_text: &str,
    operator: Operator,
) -> Option<f64> {
    let query_tokens = text::tokenize(query_text);
    let require_all = operator == Operator::And;

    field_values(document, field)
        .iter()
        .filter_map(|candidate| {
            let field_tokens = text::tokenize_value(candidate);
            text::score(&query_tokens, &field_tokens, require_all)
        })
        .fold(None, max_score)
}

fn max_score(best: Option<f64>, candidate: f64) -> Option<f64> {
    Some(match best {
        Some(best) if best >= candidate => best,
        _ => candidate,
    })
}

/// Every value a field path resolves to. Array fields expand to their
/// elements so that `term`/`range` match if any element matches, as in
/// Elasticsearch.
pub fn field_values(document: &Document, field: &str) -> Vec<Value> {
    if field == ID_FIELD {
        return match document.get_id() {
            Some(object_id) => vec![Value::String(object_id.to_string())],
            None => Vec::new(),
        };
    }

    match document.get_path(field) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(values)) => values
            .iter()
            .filter(|value| !value.is_null())
            .cloned()
            .collect(),
        Some(value) => vec![value.clone()],
    }
}

/// The single value a field resolves to, used for sorting and aggregations
pub fn field_value(document: &Document, field: &str) -> Option<Value> {
    field_values(document, field).into_iter().next()
}

fn in_range(
    candidate: &Value,
    gte: Option<&Value>,
    gt: Option<&Value>,
    lte: Option<&Value>,
    lt: Option<&Value>,
) -> bool {
    let satisfies = |bound: Option<&Value>, allowed: &[Ordering]| match bound {
        None => true,
        Some(bound) => match compare_values(candidate, bound) {
            Some(ordering) => allowed.contains(&ordering),
            None => false,
        },
    };

    satisfies(gte, &[Ordering::Greater, Ordering::Equal])
        && satisfies(gt, &[Ordering::Greater])
        && satisfies(lte, &[Ordering::Less, Ordering::Equal])
        && satisfies(lt, &[Ordering::Less])
}

/// Equality with the same cross-type numeric coercion used for ordering
pub fn values_equal(left: &Value, right: &Value) -> bool {
    match compare_values(left, right) {
        Some(ordering) => ordering == Ordering::Equal,
        None => left == right,
    }
}

/// Order two values, coercing across the numeric types and between datetimes
/// and RFC 3339 strings. Returns `None` for values that cannot be compared.
pub fn compare_values(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::Null, Value::Null) => Some(Ordering::Equal),
        (Value::Bool(left), Value::Bool(right)) => Some(left.cmp(right)),
        (Value::DateTime(left), Value::DateTime(right)) => Some(left.cmp(right)),
        (Value::DateTime(left), Value::String(right)) => {
            parse_datetime(right).map(|right| left.cmp(&right))
        }
        (Value::String(left), Value::DateTime(right)) => {
            parse_datetime(left).map(|left| left.cmp(right))
        }
        (Value::String(left), Value::String(right)) => Some(left.cmp(right)),
        (Value::ObjectId(left), Value::ObjectId(right)) => {
            Some(left.to_string().cmp(&right.to_string()))
        }
        (Value::ObjectId(left), Value::String(right)) => Some(left.to_string().cmp(right)),
        (Value::String(left), Value::ObjectId(right)) => Some(left.cmp(&right.to_string())),
        (left, right) if left.is_number() && right.is_number() => {
            left.as_f64()?.partial_cmp(&right.as_f64()?)
        }
        _ => None,
    }
}

fn parse_datetime(input: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(input)
        .ok()
        .map(|datetime| datetime.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;
    use std::collections::BTreeMap;

    fn person(name: &str, age: i32, status: &str, bio: &str) -> Document {
        let mut document = Document::new();
        document.set("name", Value::String(name.to_string()));
        document.set("age", Value::I32(age));
        document.set("status", Value::String(status.to_string()));
        document.set("bio", Value::String(bio.to_string()));
        document
    }

    fn query(json: &str) -> Query {
        Query::from_json(json).expect("query should parse")
    }

    #[test]
    fn term_matches_scalar_and_array_fields() {
        let mut document = person("Alice", 30, "active", "");
        document.set(
            "tags",
            Value::Array(vec![
                Value::String("rust".to_string()),
                Value::String("db".to_string()),
            ]),
        );

        assert!(matches(
            &query(r#"{"term": {"status": "active"}}"#),
            &document
        ));
        assert!(matches(&query(r#"{"term": {"tags": "db"}}"#), &document));
        assert!(!matches(&query(r#"{"term": {"tags": "go"}}"#), &document));
        assert!(!matches(
            &query(r#"{"term": {"status": "inactive"}}"#),
            &document
        ));
    }

    #[test]
    fn term_coerces_across_numeric_types() {
        let document = person("Alice", 30, "active", "");
        assert!(matches(&query(r#"{"term": {"age": 30}}"#), &document));
        assert!(matches(&query(r#"{"term": {"age": 30.0}}"#), &document));
    }

    #[test]
    fn term_matches_the_document_id() {
        let document = person("Alice", 30, "active", "");
        let id = document.get_id().unwrap().to_string();
        let json = format!(r#"{{"term": {{"_id": "{}"}}}}"#, id);
        assert!(matches(&query(&json), &document));
    }

    #[test]
    fn terms_matches_any_listed_value() {
        let document = person("Alice", 30, "active", "");
        assert!(matches(
            &query(r#"{"terms": {"status": ["archived", "active"]}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"terms": {"status": ["archived", "pending"]}}"#),
            &document
        ));
    }

    #[test]
    fn range_respects_inclusive_and_exclusive_bounds() {
        let document = person("Alice", 30, "active", "");
        assert!(matches(
            &query(r#"{"range": {"age": {"gte": 18, "lte": 65}}}"#),
            &document
        ));
        assert!(matches(
            &query(r#"{"range": {"age": {"gt": 29, "lt": 31}}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"range": {"age": {"gt": 30}}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"range": {"age": {"lt": 30}}}"#),
            &document
        ));
        assert!(matches(
            &query(r#"{"range": {"age": {"gte": 30}}}"#),
            &document
        ));
    }

    #[test]
    fn range_compares_strings_lexicographically() {
        let document = person("Alice", 30, "active", "");
        assert!(matches(
            &query(r#"{"range": {"name": {"gte": "A", "lt": "B"}}}"#),
            &document
        ));
    }

    #[test]
    fn match_is_case_insensitive_and_token_based() {
        let document = person("Alice", 30, "active", "The quick brown fox jumps");
        assert!(matches(&query(r#"{"match": {"bio": "QUICK"}}"#), &document));
        assert!(matches(
            &query(r#"{"match": {"bio": "fox lazy"}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"match": {"bio": {"query": "fox lazy", "operator": "and"}}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"match": {"bio": "zebra"}}"#),
            &document
        ));
    }

    #[test]
    fn match_scores_more_relevant_documents_higher() {
        let relevant = person("Alice", 30, "active", "rust rust database");
        let less_relevant = person(
            "Bob",
            30,
            "active",
            "rust is one of many programming topics",
        );

        let query = query(r#"{"match": {"bio": "rust"}}"#);
        let relevant_score = evaluate(&query, &relevant).unwrap();
        let less_relevant_score = evaluate(&query, &less_relevant).unwrap();

        assert!(relevant_score > less_relevant_score);
    }

    #[test]
    fn match_phrase_requires_adjacent_tokens_in_order() {
        let document = person("Alice", 30, "active", "the quick brown fox");
        assert!(matches(
            &query(r#"{"match_phrase": {"bio": "quick brown"}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"match_phrase": {"bio": "brown quick"}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"match_phrase": {"bio": "quick fox"}}"#),
            &document
        ));
    }

    #[test]
    fn multi_match_searches_several_fields() {
        let document = person("Alice", 30, "active", "writes database engines");
        assert!(matches(
            &query(r#"{"multi_match": {"query": "alice", "fields": ["name", "bio"]}}"#),
            &document
        ));
        assert!(matches(
            &query(r#"{"multi_match": {"query": "engines", "fields": ["name", "bio"]}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"multi_match": {"query": "zebra", "fields": ["name", "bio"]}}"#),
            &document
        ));
    }

    #[test]
    fn prefix_matches_case_insensitively() {
        let document = person("Alice", 30, "active", "");
        assert!(matches(&query(r#"{"prefix": {"name": "al"}}"#), &document));
        assert!(!matches(&query(r#"{"prefix": {"name": "bo"}}"#), &document));
    }

    #[test]
    fn exists_ignores_null_and_missing_fields() {
        let mut document = person("Alice", 30, "active", "");
        document.set("deleted_at", Value::Null);

        assert!(matches(
            &query(r#"{"exists": {"field": "name"}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"exists": {"field": "deleted_at"}}"#),
            &document
        ));
        assert!(!matches(
            &query(r#"{"exists": {"field": "missing"}}"#),
            &document
        ));
    }

    #[test]
    fn match_all_matches_everything() {
        assert!(matches(&Query::MatchAll, &Document::new()));
    }

    #[test]
    fn nested_fields_are_reachable_by_path() {
        let mut address = BTreeMap::new();
        address.insert("city".to_string(), Value::String("Seattle".to_string()));
        let mut document = person("Alice", 30, "active", "");
        document.set("address", Value::Object(address));

        assert!(matches(
            &query(r#"{"term": {"address.city": "Seattle"}}"#),
            &document
        ));
    }

    #[test]
    fn bool_combines_must_should_filter_and_must_not() {
        let document = person("Alice", 30, "active", "rust database");

        assert!(matches(
            &query(
                r#"{"bool": {
                    "must": [{"term": {"status": "active"}}],
                    "filter": [{"range": {"age": {"gte": 18}}}],
                    "must_not": [{"term": {"status": "archived"}}]
                }}"#
            ),
            &document
        ));

        assert!(!matches(
            &query(r#"{"bool": {"must_not": [{"term": {"status": "active"}}]}}"#),
            &document
        ));

        // `should` alone requires at least one clause to match
        assert!(matches(
            &query(
                r#"{"bool": {"should": [{"term": {"status": "archived"}}, {"term": {"name": "Alice"}}]}}"#
            ),
            &document
        ));
        assert!(!matches(
            &query(r#"{"bool": {"should": [{"term": {"status": "archived"}}]}}"#),
            &document
        ));

        // alongside a `must`, `should` only contributes to the score
        assert!(matches(
            &query(
                r#"{"bool": {
                    "must": [{"term": {"status": "active"}}],
                    "should": [{"term": {"name": "Bob"}}]
                }}"#
            ),
            &document
        ));
    }

    #[test]
    fn bool_honours_minimum_should_match() {
        let document = person("Alice", 30, "active", "");
        let json = r#"{"bool": {
            "should": [
                {"term": {"status": "active"}},
                {"term": {"name": "Alice"}},
                {"term": {"name": "Bob"}}
            ],
            "minimum_should_match": 3
        }}"#;
        assert!(!matches(&query(json), &document));
    }

    #[test]
    fn should_clauses_add_to_the_score() {
        let document = person("Alice", 30, "active", "");
        let with_should = evaluate(
            &query(
                r#"{"bool": {
                    "must": [{"term": {"status": "active"}}],
                    "should": [{"term": {"name": "Alice"}}]
                }}"#,
            ),
            &document,
        )
        .unwrap();
        let without_should = evaluate(
            &query(r#"{"bool": {"must": [{"term": {"status": "active"}}]}}"#),
            &document,
        )
        .unwrap();

        assert!(with_should > without_should);
    }

    #[test]
    fn filter_clauses_do_not_contribute_to_the_score() {
        let document = person("Alice", 30, "active", "");
        let filtered = evaluate(
            &query(r#"{"bool": {"filter": [{"term": {"status": "active"}}]}}"#),
            &document,
        )
        .unwrap();
        assert_eq!(filtered, 0.0);
    }

    #[test]
    fn incomparable_values_never_match() {
        let mut document = Document::new();
        document.set("name", Value::String("Alice".to_string()));
        assert!(!matches(
            &query(r#"{"range": {"name": {"gte": 5}}}"#),
            &document
        ));
    }
}
