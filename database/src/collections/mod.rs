//! Named collections of documents.
//!
//! A `Collection` wraps a `StorageEngine` with a name and keeps track of the
//! `DocumentId`s it has handed out, which gives the query layer something to
//! iterate over.

use crate::Document;
use crate::query::QueryRequest;
use crate::query::executor;
use crate::query::result::QueryResult;
use crate::storage::storage_engine::{DocumentId, StorageEngine};
use anyhow::Result;
use std::path::Path;

const DEFAULT_BUFFER_POOL_SIZE: usize = 128;

pub struct Collection {
    name: String,
    engine: StorageEngine,
    doc_ids: Vec<DocumentId>,
}

impl Collection {
    /// Open a collection backed by an existing database file
    pub fn open<S: Into<String>>(name: S, database_path: &Path) -> Result<Self> {
        Self::with_buffer_pool_size(name, database_path, DEFAULT_BUFFER_POOL_SIZE)
    }

    /// Open a collection with an explicit buffer pool size
    pub fn with_buffer_pool_size<S: Into<String>>(
        name: S,
        database_path: &Path,
        buffer_pool_size: usize,
    ) -> Result<Self> {
        let engine = StorageEngine::new(database_path, buffer_pool_size)?;
        Self::with_engine(name, engine)
    }

    /// Build a collection around an already-open storage engine
    pub fn with_engine<S: Into<String>>(name: S, mut engine: StorageEngine) -> Result<Self> {
        let doc_ids = engine
            .scan_all()?
            .into_iter()
            .map(|(doc_id, _)| doc_id)
            .collect();

        Ok(Self {
            name: name.into(),
            engine,
            doc_ids,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn doc_ids(&self) -> &[DocumentId] {
        &self.doc_ids
    }

    pub fn len(&self) -> usize {
        self.doc_ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.doc_ids.is_empty()
    }

    pub fn engine_mut(&mut self) -> &mut StorageEngine {
        &mut self.engine
    }

    pub fn insert(&mut self, document: &Document) -> Result<DocumentId> {
        let doc_id = self.engine.insert_document(document)?;
        self.doc_ids.push(doc_id);
        Ok(doc_id)
    }

    pub fn get_by_id(&mut self, doc_id: &DocumentId) -> Result<Document> {
        self.engine.get_document(doc_id)
    }

    pub fn update(&mut self, doc_id: &DocumentId, document: &Document) -> Result<DocumentId> {
        let new_id = self.engine.update_document(doc_id, document)?;
        if new_id != *doc_id {
            self.doc_ids.retain(|id| id != doc_id);
            self.doc_ids.push(new_id);
        }
        Ok(new_id)
    }

    pub fn delete(&mut self, doc_id: &DocumentId) -> Result<()> {
        self.engine.delete_document(doc_id)?;
        self.doc_ids.retain(|id| id != doc_id);
        Ok(())
    }

    /// Persist any buffered changes to disk
    pub fn flush(&mut self) -> Result<()> {
        self.engine.flush()
    }

    /// Read every document in the collection from storage
    pub fn scan(&mut self) -> Result<Vec<(DocumentId, Document)>> {
        let documents = self.engine.scan_all()?;
        self.doc_ids = documents.iter().map(|(doc_id, _)| *doc_id).collect();
        Ok(documents)
    }

    /// Run an Elasticsearch-style query against the collection
    pub fn search(&mut self, request: &QueryRequest) -> Result<QueryResult> {
        executor::execute(request, self)
    }

    /// Run a query supplied as Elasticsearch Query DSL JSON
    pub fn search_json(&mut self, request_json: &str) -> Result<QueryResult> {
        let request = QueryRequest::from_json(request_json)?;
        self.search(&request)
    }
}
