//! Phase 7 — the tests `src/storage/index.rs` has to satisfy.
//!
//! Every test is `#[ignore]`d so CI stays green while the module is a skeleton.
//! Delete the `#[ignore]` line as you make each one pass:
//!
//! ```text
//! cargo test --test integration_tests field_index -- --include-ignored
//! ```

use database::Document;
use database::document::types::Value;
use database::storage::index::FieldIndex;
use database::storage::storage_engine::DocumentId;

fn doc(field: &str, value: Value) -> Document {
    let mut document = Document::new();
    document.set(field, value);
    document
}

fn id(slot: u16) -> DocumentId {
    DocumentId::new(0, slot)
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn lookup_finds_documents_by_exact_value() {
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("age", Value::I32(30)));
    index.insert(id(2), &doc("age", Value::I32(25)));
    index.insert(id(3), &doc("age", Value::I32(30)));

    let mut found = index.lookup(&Value::I32(30));
    found.sort_by_key(|doc_id| doc_id.slot_id());
    assert_eq!(found, vec![id(1), id(3)]);
    assert!(index.lookup(&Value::I32(99)).is_empty());
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn documents_without_the_field_are_not_indexed() {
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("name", Value::String("Alice".into())));

    assert!(index.is_empty());
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn numeric_types_share_a_key() {
    // A field stored as I32 in one document and I64/F64 in another must still be
    // one logical value, or range queries silently lose rows.
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("age", Value::I32(30)));
    index.insert(id(2), &doc("age", Value::I64(30)));
    index.insert(id(3), &doc("age", Value::F64(30.0)));

    assert_eq!(index.len(), 1);
    assert_eq!(index.lookup(&Value::I32(30)).len(), 3);
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn array_fields_are_indexed_per_element() {
    let mut index = FieldIndex::new("tags");
    index.insert(
        id(1),
        &doc(
            "tags",
            Value::Array(vec![
                Value::String("rust".into()),
                Value::String("db".into()),
            ]),
        ),
    );

    assert_eq!(index.len(), 2);
    assert_eq!(index.lookup(&Value::String("rust".into())), vec![id(1)]);
    assert_eq!(index.lookup(&Value::String("db".into())), vec![id(1)]);
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn inserting_the_same_document_twice_does_not_duplicate_it() {
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("age", Value::I32(30)));
    index.insert(id(1), &doc("age", Value::I32(30)));

    assert_eq!(index.lookup(&Value::I32(30)), vec![id(1)]);
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn range_respects_inclusive_and_exclusive_bounds() {
    let mut index = FieldIndex::new("age");
    for (slot, age) in [(1u16, 19), (2, 25), (3, 30), (4, 41), (5, 52)] {
        index.insert(id(slot), &doc("age", Value::I32(age)));
    }

    let mut inclusive = index.range(Some((&Value::I32(25), true)), Some((&Value::I32(41), true)));
    inclusive.sort_by_key(|doc_id| doc_id.slot_id());
    assert_eq!(inclusive, vec![id(2), id(3), id(4)]);

    let mut exclusive = index.range(
        Some((&Value::I32(25), false)),
        Some((&Value::I32(41), false)),
    );
    exclusive.sort_by_key(|doc_id| doc_id.slot_id());
    assert_eq!(exclusive, vec![id(3)]);

    let mut open_ended = index.range(Some((&Value::I32(41), true)), None);
    open_ended.sort_by_key(|doc_id| doc_id.slot_id());
    assert_eq!(open_ended, vec![id(4), id(5)]);
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn remove_drops_the_document_and_empty_keys() {
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("age", Value::I32(30)));
    index.insert(id(2), &doc("age", Value::I32(30)));
    index.insert(id(3), &doc("age", Value::I32(41)));

    index.remove(&id(1));
    assert_eq!(index.lookup(&Value::I32(30)), vec![id(2)]);

    index.remove(&id(2));
    // the 30 key should be gone entirely, not left as an empty posting list
    assert_eq!(index.len(), 1);
}

#[test]
#[ignore = "phase 7 not implemented yet"]
fn update_moves_a_document_to_its_new_key() {
    let mut index = FieldIndex::new("age");
    index.insert(id(1), &doc("age", Value::I32(30)));

    index.update(id(1), &doc("age", Value::I32(31)));

    assert!(index.lookup(&Value::I32(30)).is_empty());
    assert_eq!(index.lookup(&Value::I32(31)), vec![id(1)]);
    assert_eq!(index.len(), 1);
}
