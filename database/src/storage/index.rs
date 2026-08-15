//! Phase 7 — field indexes.
//!
//! SCAFFOLD: every function below is `todo!()` on purpose. Implement them one at
//! a time and delete the `#[ignore]` attributes in
//! `tests/integration/field_index_test.rs` as each group starts passing.
//!
//! # What an index is here
//!
//! An index is a sorted map from a field's value to the documents holding that
//! value:
//!
//! ```text
//! "age" -> { 19 -> [doc3], 25 -> [doc2], 30 -> [doc1], 41 -> [doc5] }
//! ```
//!
//! A `term` query becomes one map lookup, and a `range` query becomes a range
//! scan over a contiguous span of keys, instead of deserializing every document
//! in the file. That is the entire point: turn O(documents) into
//! O(log n + matches).
//!
//! # Design questions to answer before you write code
//!
//! 1. **Ordering.** `BTreeMap` needs `Ord`, but `Value` cannot implement it
//!    directly: `F64` holds `f64`, which is only `PartialOrd` (NaN breaks
//!    totality), and there is no obvious ordering *between* variants. Hence
//!    `IndexKey` below — you decide the total order. Two decisions to make:
//!    where NaN goes, and whether `I32(5)`, `I64(5)` and `F64(5.0)` are the same
//!    key. If they are not the same key, a range query over `age` silently
//!    misses documents that stored their age as a different numeric type. If
//!    they are, `IndexKey` must normalize numbers on the way in.
//! 2. **Multi-valued fields.** A document whose field is an array (`tags:
//!    ["a", "b"]`) should be reachable under *both* keys, which means one
//!    document can appear under several keys — and must be removed from all of
//!    them on delete.
//! 3. **Missing fields.** A document without the field is not in the index at
//!    all. Note the consequence: an index can never answer "field does not
//!    exist" or a negated query, only positive lookups.
//! 4. **Invalidation.** `update` is delete-then-insert, and the value may have
//!    changed, so you cannot find the old entry by looking at the *new*
//!    document. Either re-read the old document before overwriting it, or keep a
//!    reverse map `DocumentId -> Vec<IndexKey>`. Pick one and say why in the PR.
//! 5. **Persistence.** `PageType::Index` already exists. Serializing the index
//!    to its own pages is the last step — get the in-memory version correct and
//!    benchmarked first, then decide whether rebuilding from a scan at startup
//!    is good enough for now.
//!
//! # Suggested order
//!
//! `IndexKey` ordering -> `insert`/`lookup` -> `range` -> `remove`/`update` ->
//! executor integration -> benchmark vs. full scan -> persistence.

use crate::document::types::Value;
use crate::storage::storage_engine::DocumentId;
use std::collections::BTreeMap;

/// A totally-ordered wrapper around `Value`, usable as a `BTreeMap` key.
///
/// Only values that can be ordered belong here; `Array` and `Object` are not
/// indexable as a whole (an array is indexed element-by-element instead).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndexKey {
    // TODO: define the variants and their order. Deriving Ord orders by variant
    // declaration order first, then by payload, so the order you list them in
    // *is* the cross-type order. Numbers likely need to collapse into a single
    // variant with a normalized representation so I32/I64/F64 compare correctly.
}

impl IndexKey {
    /// Convert a scalar `Value` into an index key.
    ///
    /// Returns `None` for values that are not indexable (containers, and
    /// whatever else you decide to exclude).
    pub fn from_value(value: &Value) -> Option<Self> {
        let _ = value;
        todo!("map Value -> IndexKey, normalizing numeric types")
    }
}

/// A single-field index: field value -> the documents containing it.
#[derive(Debug, Default)]
pub struct FieldIndex {
    field: String,
    entries: BTreeMap<IndexKey, Vec<DocumentId>>,
}

impl FieldIndex {
    /// Create an empty index over `field`.
    ///
    /// `field` uses the same dotted-path syntax as queries (`"address.city"`).
    pub fn new<S: Into<String>>(field: S) -> Self {
        let _ = field.into();
        todo!("construct an empty index")
    }

    /// The field this index covers.
    pub fn field(&self) -> &str {
        &self.field
    }

    /// Number of distinct keys in the index.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Index `doc_id` under every indexable value the document has for this
    /// field.
    ///
    /// An array field produces one entry per element. A document missing the
    /// field is not indexed. Inserting the same `doc_id` twice under the same
    /// key must not duplicate it.
    pub fn insert(&mut self, doc_id: DocumentId, document: &crate::Document) {
        let _ = (doc_id, document);
        todo!("extract field values, convert to IndexKey, append doc_id")
    }

    /// Remove every entry pointing at `doc_id`.
    ///
    /// Keys whose posting list becomes empty should be dropped, otherwise the
    /// index grows forever under churn.
    pub fn remove(&mut self, doc_id: &DocumentId) {
        let _ = doc_id;
        todo!("remove doc_id from all posting lists it appears in")
    }

    /// Re-index a document whose contents changed.
    pub fn update(&mut self, doc_id: DocumentId, document: &crate::Document) {
        let _ = (doc_id, document);
        todo!("remove then insert — see design question 4 about finding old keys")
    }

    /// Documents whose field equals `value` (the `term` query path).
    pub fn lookup(&self, value: &Value) -> Vec<DocumentId> {
        let _ = value;
        todo!("single key lookup")
    }

    /// Documents whose field falls within the given bounds (the `range` query
    /// path). `None` means unbounded on that side; the booleans say whether the
    /// bound is inclusive (`gte`/`lte`) or exclusive (`gt`/`lt`).
    ///
    /// This should be a `BTreeMap::range` call, not a filter over every key —
    /// if you find yourself iterating all entries, the index is buying nothing.
    pub fn range(
        &self,
        lower: Option<(&Value, bool)>,
        upper: Option<(&Value, bool)>,
    ) -> Vec<DocumentId> {
        let _ = (lower, upper);
        todo!("bounded BTreeMap range scan, deduplicated")
    }
}
