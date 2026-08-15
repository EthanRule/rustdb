use database::query::result::AggResult;
use database::storage::file::DatabaseFile;
use database::storage::storage_engine::StorageEngine;
use database::{Collection, Document, Value};
use std::path::PathBuf;
use tempfile::TempDir;

fn new_collection(name: &str) -> (TempDir, Collection) {
    let temp_dir = TempDir::new().expect("failed to create temp directory");
    let db_path: PathBuf = temp_dir.path().join(format!("{}.db", name));

    let database_file = DatabaseFile::create(&db_path).expect("failed to create database file");
    drop(database_file);

    let engine = StorageEngine::new(&db_path, 16).expect("failed to open storage engine");
    let collection = Collection::with_engine(name, engine).expect("failed to open collection");

    (temp_dir, collection)
}

fn employee(name: &str, age: i32, department: &str, bio: &str) -> Document {
    let mut document = Document::new();
    document.set("name", Value::String(name.to_string()));
    document.set("age", Value::I32(age));
    document.set("department", Value::String(department.to_string()));
    document.set("bio", Value::String(bio.to_string()));
    document
}

fn seed(collection: &mut Collection) {
    let employees = [
        ("Alice", 30, "engineering", "builds rust database engines"),
        ("Bob", 25, "sales", "sells databases to customers"),
        (
            "Carol",
            41,
            "engineering",
            "rust rust compilers and storage",
        ),
        ("Dave", 19, "support", "answers questions about rust"),
        ("Erin", 52, "sales", "runs the sales organisation"),
    ];

    for (name, age, department, bio) in employees {
        collection
            .insert(&employee(name, age, department, bio))
            .expect("failed to insert document");
    }
}

fn names(result: &database::QueryResult) -> Vec<String> {
    result
        .hits
        .iter()
        .map(|hit| hit.document.get("name").unwrap().to_string())
        .collect()
}

#[test]
fn scan_all_returns_every_stored_document() {
    let (_temp_dir, mut collection) = new_collection("scan");
    seed(&mut collection);

    let documents = collection.scan().expect("scan should succeed");
    assert_eq!(documents.len(), 5);
    assert_eq!(collection.len(), 5);

    let mut names: Vec<String> = documents
        .iter()
        .map(|(_, document)| document.get("name").unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(names, vec!["Alice", "Bob", "Carol", "Dave", "Erin"]);
}

#[test]
fn scan_all_skips_deleted_documents() {
    let (_temp_dir, mut collection) = new_collection("scan_deleted");
    seed(&mut collection);

    let doc_id = collection.doc_ids()[0];
    collection.delete(&doc_id).expect("delete should succeed");

    let documents = collection.scan().expect("scan should succeed");
    assert_eq!(documents.len(), 4);
}

#[test]
fn documents_survive_reopening_the_database() {
    let temp_dir = TempDir::new().unwrap();
    let db_path = temp_dir.path().join("reopen.db");
    drop(DatabaseFile::create(&db_path).unwrap());

    {
        let engine = StorageEngine::new(&db_path, 16).unwrap();
        let mut collection = Collection::with_engine("people", engine).unwrap();
        seed(&mut collection);
        collection.flush().expect("flush should succeed");
    }

    let mut collection = Collection::open("people", &db_path).expect("reopen should succeed");
    let result = collection
        .search_json(r#"{"query": {"term": {"department": "sales"}}, "sort": [{"age": "asc"}]}"#)
        .expect("search should succeed");

    assert_eq!(names(&result), vec!["Bob", "Erin"]);
}

#[test]
fn bool_query_filters_sorts_and_paginates() {
    let (_temp_dir, mut collection) = new_collection("bool");
    seed(&mut collection);

    let result = collection
        .search_json(
            r#"{
                "query": {
                    "bool": {
                        "must": [{ "term": { "department": "engineering" } }],
                        "filter": [{ "range": { "age": { "gte": 18, "lte": 65 } } }],
                        "must_not": [{ "term": { "name": "Carol" } }]
                    }
                },
                "sort": [{ "age": "desc" }],
                "size": 10
            }"#,
        )
        .expect("search should succeed");

    assert_eq!(result.total, 1);
    assert_eq!(names(&result), vec!["Alice"]);
}

#[test]
fn full_text_search_ranks_by_relevance() {
    let (_temp_dir, mut collection) = new_collection("relevance");
    seed(&mut collection);

    let result = collection
        .search_json(r#"{"query": {"match": {"bio": "rust database"}}}"#)
        .expect("search should succeed");

    // Bob's "databases" does not match: the analyzer does not stem tokens
    assert_eq!(result.total, 3);
    // Alice matches both terms, the others only match "rust"
    assert_eq!(names(&result)[0], "Alice");
    assert!(result.max_score.unwrap() > 0.0);
}

#[test]
fn aggregations_summarise_the_matched_documents() {
    let (_temp_dir, mut collection) = new_collection("aggs");
    seed(&mut collection);

    let result = collection
        .search_json(
            r#"{
                "size": 0,
                "aggs": {
                    "by_department": { "terms": { "field": "department" } },
                    "avg_age": { "avg": { "field": "age" } },
                    "age_ranges": {
                        "range": {
                            "field": "age",
                            "ranges": [{ "to": 30 }, { "from": 30 }]
                        }
                    }
                }
            }"#,
        )
        .expect("search should succeed");

    assert!(result.hits.is_empty());
    assert_eq!(result.total, 5);

    let AggResult::Terms(buckets) = result.aggregations.get("by_department").unwrap() else {
        panic!("expected terms buckets");
    };
    assert_eq!(buckets[0].key, Value::String("engineering".to_string()));
    assert_eq!(buckets[0].doc_count, 2);

    assert_eq!(
        result.aggregations.get("avg_age"),
        Some(&AggResult::Value(Some(33.4)))
    );

    let AggResult::Range(ranges) = result.aggregations.get("age_ranges").unwrap() else {
        panic!("expected range buckets");
    };
    assert_eq!(ranges[0].doc_count, 2);
    assert_eq!(ranges[1].doc_count, 3);
}

#[test]
fn source_filtering_trims_returned_documents() {
    let (_temp_dir, mut collection) = new_collection("source");
    seed(&mut collection);

    let result = collection
        .search_json(r#"{"query": {"term": {"name": "Alice"}}, "_source": ["name", "age"]}"#)
        .expect("search should succeed");

    let document = &result.hits[0].document;
    assert_eq!(document.len(), 2);
    assert_eq!(document.get("name").unwrap().to_string(), "Alice");
    assert!(document.get("bio").is_none());
}

#[test]
fn invalid_queries_are_rejected() {
    let (_temp_dir, mut collection) = new_collection("invalid");
    seed(&mut collection);

    assert!(
        collection
            .search_json(r#"{"query": {"fuzzy": {"name": "alice"}}}"#)
            .is_err()
    );
    assert!(collection.search_json("{ not json").is_err());
}
