//! Aggregations over the documents matched by a query.

use crate::Document;
use crate::document::types::Value;
use crate::query::evaluator::{compare_values, field_values, values_equal};
use crate::query::result::{AggResult, RangeBucket, StatsResult, TermsBucket};
use crate::query::{Aggregation, RangeBucketSpec};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Run every named aggregation against the matched documents
pub fn run_aggs(
    aggs: &BTreeMap<String, Aggregation>,
    documents: &[Document],
) -> BTreeMap<String, AggResult> {
    aggs.iter()
        .map(|(name, aggregation)| (name.clone(), run_agg(aggregation, documents)))
        .collect()
}

/// Run a single aggregation against the matched documents
pub fn run_agg(aggregation: &Aggregation, documents: &[Document]) -> AggResult {
    match aggregation {
        Aggregation::ValueCount { field } => {
            AggResult::Count(collect_values(documents, field).len() as u64)
        }
        Aggregation::Avg { field } => {
            let numbers = collect_numbers(documents, field);
            AggResult::Value(if numbers.is_empty() {
                None
            } else {
                Some(numbers.iter().sum::<f64>() / numbers.len() as f64)
            })
        }
        Aggregation::Sum { field } => {
            let numbers = collect_numbers(documents, field);
            AggResult::Value(Some(numbers.iter().sum()))
        }
        Aggregation::Min { field } => AggResult::Value(
            collect_numbers(documents, field)
                .into_iter()
                .fold(None, |best: Option<f64>, number| {
                    Some(best.map_or(number, |best| best.min(number)))
                }),
        ),
        Aggregation::Max { field } => AggResult::Value(
            collect_numbers(documents, field)
                .into_iter()
                .fold(None, |best: Option<f64>, number| {
                    Some(best.map_or(number, |best| best.max(number)))
                }),
        ),
        Aggregation::Stats { field } => {
            let numbers = collect_numbers(documents, field);
            let sum: f64 = numbers.iter().sum();
            AggResult::Stats(StatsResult {
                count: numbers.len() as u64,
                min: numbers.iter().copied().fold(None, |best: Option<f64>, n| {
                    Some(best.map_or(n, |best| best.min(n)))
                }),
                max: numbers.iter().copied().fold(None, |best: Option<f64>, n| {
                    Some(best.map_or(n, |best| best.max(n)))
                }),
                avg: (!numbers.is_empty()).then(|| sum / numbers.len() as f64),
                sum,
            })
        }
        Aggregation::Terms { field, size } => {
            AggResult::Terms(terms_buckets(documents, field, *size))
        }
        Aggregation::Range { field, ranges } => {
            AggResult::Range(range_buckets(documents, field, ranges))
        }
    }
}

fn collect_values(documents: &[Document], field: &str) -> Vec<Value> {
    documents
        .iter()
        .flat_map(|document| field_values(document, field))
        .collect()
}

fn collect_numbers(documents: &[Document], field: &str) -> Vec<f64> {
    collect_values(documents, field)
        .iter()
        .filter_map(Value::as_f64)
        .collect()
}

fn terms_buckets(documents: &[Document], field: &str, size: usize) -> Vec<TermsBucket> {
    let mut buckets: Vec<TermsBucket> = Vec::new();

    for value in collect_values(documents, field) {
        match buckets
            .iter_mut()
            .find(|bucket| values_equal(&bucket.key, &value))
        {
            Some(bucket) => bucket.doc_count += 1,
            None => buckets.push(TermsBucket {
                key: value,
                doc_count: 1,
            }),
        }
    }

    // Most frequent first, ties broken by key so results are deterministic
    buckets.sort_by(|left, right| {
        right
            .doc_count
            .cmp(&left.doc_count)
            .then_with(|| compare_values(&left.key, &right.key).unwrap_or(Ordering::Equal))
            .then_with(|| left.key.to_string().cmp(&right.key.to_string()))
    });
    buckets.truncate(size);
    buckets
}

fn range_buckets(
    documents: &[Document],
    field: &str,
    ranges: &[RangeBucketSpec],
) -> Vec<RangeBucket> {
    let numbers = collect_numbers(documents, field);

    ranges
        .iter()
        .map(|range| RangeBucket {
            key: range.label(),
            from: range.from,
            to: range.to,
            doc_count: numbers
                .iter()
                .filter(|number| {
                    range.from.is_none_or(|from| **number >= from)
                        && range.to.is_none_or(|to| **number < to)
                })
                .count(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::QueryRequest;

    fn orders() -> Vec<Document> {
        [("shipped", 10.0), ("pending", 25.0), ("shipped", 40.0)]
            .into_iter()
            .map(|(status, total)| {
                let mut document = Document::new();
                document.set("status", Value::String(status.to_string()));
                document.set("total", Value::F64(total));
                document
            })
            .collect()
    }

    fn agg(json: &str) -> Aggregation {
        let request =
            QueryRequest::from_json(&format!(r#"{{"aggs": {{"a": {}}}}}"#, json)).unwrap();
        request.aggs.get("a").unwrap().clone()
    }

    #[test]
    fn terms_aggregation_counts_each_distinct_value() {
        let result = run_agg(&agg(r#"{"terms": {"field": "status"}}"#), &orders());
        assert_eq!(
            result,
            AggResult::Terms(vec![
                TermsBucket {
                    key: Value::String("shipped".to_string()),
                    doc_count: 2
                },
                TermsBucket {
                    key: Value::String("pending".to_string()),
                    doc_count: 1
                },
            ])
        );
    }

    #[test]
    fn terms_aggregation_respects_size() {
        let result = run_agg(
            &agg(r#"{"terms": {"field": "status", "size": 1}}"#),
            &orders(),
        );
        let AggResult::Terms(buckets) = result else {
            panic!("expected terms buckets");
        };
        assert_eq!(buckets.len(), 1);
    }

    #[test]
    fn metric_aggregations() {
        let documents = orders();
        assert_eq!(
            run_agg(&agg(r#"{"value_count": {"field": "total"}}"#), &documents),
            AggResult::Count(3)
        );
        assert_eq!(
            run_agg(&agg(r#"{"sum": {"field": "total"}}"#), &documents),
            AggResult::Value(Some(75.0))
        );
        assert_eq!(
            run_agg(&agg(r#"{"avg": {"field": "total"}}"#), &documents),
            AggResult::Value(Some(25.0))
        );
        assert_eq!(
            run_agg(&agg(r#"{"min": {"field": "total"}}"#), &documents),
            AggResult::Value(Some(10.0))
        );
        assert_eq!(
            run_agg(&agg(r#"{"max": {"field": "total"}}"#), &documents),
            AggResult::Value(Some(40.0))
        );
    }

    #[test]
    fn metric_aggregations_on_a_missing_field_are_empty() {
        assert_eq!(
            run_agg(&agg(r#"{"avg": {"field": "missing"}}"#), &orders()),
            AggResult::Value(None)
        );
        assert_eq!(
            run_agg(&agg(r#"{"value_count": {"field": "missing"}}"#), &orders()),
            AggResult::Count(0)
        );
    }

    #[test]
    fn stats_aggregation_reports_every_metric() {
        let result = run_agg(&agg(r#"{"stats": {"field": "total"}}"#), &orders());
        assert_eq!(
            result,
            AggResult::Stats(StatsResult {
                count: 3,
                min: Some(10.0),
                max: Some(40.0),
                avg: Some(25.0),
                sum: 75.0,
            })
        );
    }

    #[test]
    fn range_aggregation_buckets_are_half_open() {
        let result = run_agg(
            &agg(
                r#"{"range": {"field": "total", "ranges": [{"to": 25}, {"from": 25, "to": 40}, {"from": 40}]}}"#,
            ),
            &orders(),
        );
        let AggResult::Range(buckets) = result else {
            panic!("expected range buckets");
        };
        assert_eq!(
            buckets
                .iter()
                .map(|bucket| bucket.doc_count)
                .collect::<Vec<_>>(),
            vec![1, 1, 1]
        );
        assert_eq!(buckets[0].key, "*-25");
    }
}
