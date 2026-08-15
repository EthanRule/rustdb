//! Running a full search request against a collection.

use crate::Document;
use crate::collections::Collection;
use crate::query::aggregator;
use crate::query::evaluator::{self, compare_values, field_value};
use crate::query::result::{Hit, QueryResult};
use crate::query::{QueryRequest, SortClause, SortOrder, SourceFilter};
use anyhow::Result;
use std::cmp::Ordering;

/// Elasticsearch's default page size
pub const DEFAULT_SIZE: usize = 10;

/// Scan a collection and run the request against every document
pub fn execute(request: &QueryRequest, collection: &mut Collection) -> Result<QueryResult> {
    let documents: Vec<Document> = collection
        .scan()?
        .into_iter()
        .map(|(_, document)| document)
        .collect();

    Ok(execute_on_documents(request, &documents))
}

/// Run the request against an in-memory set of documents
pub fn execute_on_documents(request: &QueryRequest, documents: &[Document]) -> QueryResult {
    let query = request.query();

    // 1. Filter and score
    let mut scored: Vec<(f64, &Document)> = documents
        .iter()
        .filter_map(|document| evaluator::evaluate(&query, document).map(|score| (score, document)))
        .collect();

    let total = scored.len();
    let max_score = scored
        .iter()
        .map(|(score, _)| *score)
        .fold(None, |best: Option<f64>, score| {
            Some(best.map_or(score, |best| best.max(score)))
        });

    // 2. Aggregate over everything that matched, before pagination
    let matched: Vec<Document> = scored
        .iter()
        .map(|(_, document)| (*document).clone())
        .collect();
    let aggregations = aggregator::run_aggs(&request.aggs, &matched);

    // 3. Sort
    sort_hits(&mut scored, &request.sort);

    // 4. Paginate
    let from = request.from.unwrap_or(0);
    let size = request.size.unwrap_or(DEFAULT_SIZE);
    let page: Vec<(f64, &Document)> = scored.into_iter().skip(from).take(size).collect();

    // 5. Project `_source`
    let hits = page
        .into_iter()
        .map(|(score, document)| Hit {
            id: document.get_id().map(|object_id| object_id.to_string()),
            score: Some(score),
            document: project(document, request.source.as_ref()),
        })
        .collect();

    QueryResult {
        total,
        max_score,
        hits,
        aggregations,
    }
}

fn sort_hits(scored: &mut [(f64, &Document)], sort: &[SortClause]) {
    if sort.is_empty() {
        // Relevance order by default; the sort is stable so equally scored
        // documents keep their scan order
        scored.sort_by(|left, right| right.0.partial_cmp(&left.0).unwrap_or(Ordering::Equal));
        return;
    }

    scored.sort_by(|left, right| {
        for clause in sort {
            let ordering = if clause.is_score() {
                directed(
                    left.0.partial_cmp(&right.0).unwrap_or(Ordering::Equal),
                    clause.order,
                )
            } else {
                compare_fields(left.1, right.1, &clause.field, clause.order)
            };

            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });
}

/// Compare two documents on a field. Documents missing the field sort last,
/// independent of the sort direction, as Elasticsearch does by default.
fn compare_fields(left: &Document, right: &Document, field: &str, order: SortOrder) -> Ordering {
    match (field_value(left, field), field_value(right, field)) {
        (Some(left), Some(right)) => directed(
            compare_values(&left, &right).unwrap_or(Ordering::Equal),
            order,
        ),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn directed(ordering: Ordering, order: SortOrder) -> Ordering {
    match order {
        SortOrder::Asc => ordering,
        SortOrder::Desc => ordering.reverse(),
    }
}

fn project(document: &Document, source: Option<&SourceFilter>) -> Document {
    let Some(source) = source else {
        return document.clone();
    };

    let mut projected = match document.get_id() {
        Some(object_id) => Document::with_id(object_id.clone()),
        None => Document::new(),
    };

    for (field, value) in document.iter() {
        if source.keeps(field) {
            projected.set(field.clone(), value.clone());
        }
    }

    projected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::types::Value;

    fn people() -> Vec<Document> {
        [
            ("Alice", 30, "active", "rust database engine"),
            ("Bob", 25, "inactive", "python data pipelines"),
            ("Carol", 41, "active", "rust rust systems programming"),
            ("Dave", 19, "active", "javascript frontends"),
        ]
        .into_iter()
        .map(|(name, age, status, bio)| {
            let mut document = Document::new();
            document.set("name", Value::String(name.to_string()));
            document.set("age", Value::I32(age));
            document.set("status", Value::String(status.to_string()));
            document.set("bio", Value::String(bio.to_string()));
            document
        })
        .collect()
    }

    fn run(json: &str) -> QueryResult {
        let request = QueryRequest::from_json(json).expect("request should parse");
        execute_on_documents(&request, &people())
    }

    fn names(result: &QueryResult) -> Vec<String> {
        result
            .hits
            .iter()
            .map(|hit| hit.document.get("name").unwrap().to_string())
            .collect()
    }

    #[test]
    fn bool_query_with_range_and_term_is_paginated() {
        let result = run(r#"{
                "query": {
                    "bool": {
                        "must": [
                            { "term": { "status": "active" } },
                            { "range": { "age": { "gte": 18, "lte": 40 } } }
                        ]
                    }
                },
                "sort": [{ "age": "asc" }],
                "from": 1,
                "size": 1
            }"#);

        assert_eq!(result.total, 2);
        assert_eq!(names(&result), vec!["Alice"]);
    }

    #[test]
    fn sorts_ascending_and_descending() {
        let ascending = run(r#"{"sort": [{"age": "asc"}]}"#);
        assert_eq!(names(&ascending), vec!["Dave", "Bob", "Alice", "Carol"]);

        let descending = run(r#"{"sort": {"age": {"order": "desc"}}}"#);
        assert_eq!(names(&descending), vec!["Carol", "Alice", "Bob", "Dave"]);
    }

    #[test]
    fn documents_missing_the_sort_field_come_last() {
        let mut documents = people();
        let mut unranked = Document::new();
        unranked.set("name", Value::String("Eve".to_string()));
        documents.push(unranked);

        let request = QueryRequest::from_json(r#"{"sort": [{"age": "desc"}]}"#).unwrap();
        let result = execute_on_documents(&request, &documents);

        assert_eq!(
            result
                .hits
                .last()
                .unwrap()
                .document
                .get("name")
                .unwrap()
                .to_string(),
            "Eve"
        );
    }

    #[test]
    fn ranks_by_relevance_when_no_sort_is_given() {
        let result = run(r#"{"query": {"match": {"bio": "rust"}}}"#);
        assert_eq!(names(&result), vec!["Carol", "Alice"]);
        assert!(result.max_score.unwrap() > 0.0);
    }

    #[test]
    fn defaults_to_ten_hits() {
        let result = run("{}");
        assert_eq!(result.total, 4);
        assert_eq!(result.hits.len(), 4);

        let mut documents = Vec::new();
        for index in 0..25 {
            let mut document = Document::new();
            document.set("index", Value::I32(index));
            documents.push(document);
        }
        let request = QueryRequest::default();
        let result = execute_on_documents(&request, &documents);
        assert_eq!(result.total, 25);
        assert_eq!(result.hits.len(), DEFAULT_SIZE);
    }

    #[test]
    fn source_filtering_includes_and_excludes_fields() {
        let included = run(r#"{"_source": ["name"], "size": 1, "sort": [{"age": "asc"}]}"#);
        let document = &included.hits[0].document;
        assert!(document.get("name").is_some());
        assert!(document.get("age").is_none());

        let excluded = run(r#"{"_source": {"excludes": ["bio"]}, "size": 1}"#);
        let document = &excluded.hits[0].document;
        assert!(document.get("bio").is_none());
        assert!(document.get("name").is_some());

        let disabled = run(r#"{"_source": false, "size": 1}"#);
        assert!(disabled.hits[0].document.is_empty());
    }

    #[test]
    fn aggregations_run_over_all_matches_not_just_the_page() {
        let result = run(r#"{
                "query": { "term": { "status": "active" } },
                "size": 1,
                "aggs": {
                    "avg_age": { "avg": { "field": "age" } },
                    "by_status": { "terms": { "field": "status" } }
                }
            }"#);

        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.total, 3);
        assert_eq!(
            result.aggregations.get("avg_age"),
            Some(&crate::query::result::AggResult::Value(Some(30.0)))
        );
    }

    #[test]
    fn response_json_has_the_elasticsearch_shape() {
        let result = run(r#"{"query": {"term": {"status": "inactive"}}}"#);
        let json = result.to_json_value();

        assert_eq!(json["hits"]["total"]["value"], 1);
        assert_eq!(json["hits"]["total"]["relation"], "eq");
        assert_eq!(json["hits"]["hits"][0]["_source"]["name"], "Bob");
        assert!(json["hits"]["hits"][0]["_id"].is_string());
        assert!(json["hits"]["hits"][0]["_score"].is_number());
    }
}
