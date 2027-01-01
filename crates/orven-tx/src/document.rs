use crate::{
    CommitReceipt, CommitSequence, Transaction, TransactionError, catalog::catalog_revision,
};
use orven_catalog::{CatalogError, CollectionMetadata, CollectionSelector};
use orven_core::{
    Revision,
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId, TransactionId},
    page::PageReader,
    value::DocumentValue,
};
use orven_document::{
    DocumentBody, DocumentError, RecordIdentity, SchemaIdentity, StoredDocument, ValueLimits,
    generate_record_id,
};

#[derive(Clone)]
pub struct PendingDocumentWrite {
    transaction: TransactionId,
    branch: orven_branch::BranchIdentity,
    identity: RecordIdentity,
    revision: Revision,
    schema: Option<SchemaIdentity>,
}
pub struct CommittedDocumentRevision {
    pub identity: RecordIdentity,
    pub revision: Revision,
    pub schema: Option<SchemaIdentity>,
    pub commit_sequence: CommitSequence,
    pub branch: orven_branch::BranchIdentity,
}
impl PendingDocumentWrite {
    pub fn identity(&self) -> &RecordIdentity {
        &self.identity
    }
    pub fn staged_revision(&self) -> Revision {
        self.revision
    }
    pub fn committed(
        &self,
        receipt: &CommitReceipt,
    ) -> Result<CommittedDocumentRevision, TransactionError> {
        if receipt.identity().id() != &self.transaction
            || receipt.identity().branch() != &self.branch
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let changes = receipt.changes().ok_or(DocumentError::Missing)?;
        let key = orven_catalog::RootKey::new(
            orven_catalog::RootKind::Collection,
            self.identity.collection().as_str(),
        )?;
        let bytes = changes
            .entries()
            .iter()
            .find(|entry| {
                entry.root_key() == &key
                    && entry.key() == self.identity.record().as_str().as_bytes()
            })
            .and_then(|entry| entry.after())
            .ok_or(DocumentError::Conflict)?;
        let document = StoredDocument::decode(
            bytes,
            ValueLimits {
                maximum_bytes: 16_777_216,
                maximum_string_bytes: 16_777_216,
                maximum_binary_bytes: 16_777_216,
                maximum_working_bytes: 67_108_864,
                maximum_fields: 4096,
                ..ValueLimits::default()
            },
        )?;
        if document.identity() != &self.identity
            || document.revision() != self.revision
            || document.schema() != self.schema
        {
            return Err(DocumentError::Conflict.into());
        }
        Ok(CommittedDocumentRevision {
            identity: self.identity.clone(),
            revision: self.revision,
            schema: self.schema,
            commit_sequence: receipt.commit_sequence(),
            branch: self.branch.clone(),
        })
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn delete_document(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let previous = self
            .read_stored_document(&metadata, id, limits, cancel)?
            .filter(|record| !record.is_deleted())
            .ok_or(DocumentError::Missing)?;
        let tombstone = previous.tombstone(catalog_revision()?)?;
        let pending = self.stage_document(&tombstone, limits, cancel)?;
        Ok((self, pending))
    }
    pub fn patch_document(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        operations: &[orven_document::PatchOperation],
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let previous = self
            .read_stored_document(&metadata, id, limits, cancel)?
            .filter(|record| !record.is_deleted())
            .ok_or(DocumentError::Missing)?;
        let identity = previous.identity().clone();
        let body = orven_document::patch_body(
            previous.into_body().ok_or(DocumentError::Missing)?,
            operations,
            limits,
        )?;
        let (body, schema) =
            self.prepare_document_body(collection, body.into_value(), limits, cancel)?;
        let document = StoredDocument::new(identity, catalog_revision()?, schema, body);
        let pending = self.stage_document(&document, limits, cancel)?;
        Ok((self, pending))
    }
    pub fn document(
        &mut self,
        collection: &CollectionId,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<Option<StoredDocument>, TransactionError> {
        let metadata = self.document_metadata(collection, cancel)?;
        Ok(self
            .read_stored_document(&metadata, id, limits, cancel)?
            .filter(|document| !document.is_deleted()))
    }
    pub(crate) fn document_metadata(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<CollectionMetadata, TransactionError> {
        self.collection(CollectionSelector::Id(collection), cancel)?
            .ok_or_else(|| CatalogError::Missing.into())
    }
    pub(crate) fn read_stored_document(
        &mut self,
        collection: &CollectionMetadata,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<Option<StoredDocument>, TransactionError> {
        let Some(bytes) = self.read_bytes(
            &collection.data_root_key()?,
            id.as_str().as_bytes(),
            limits.maximum_bytes.saturating_add(1024),
            cancel,
        )?
        else {
            return Ok(None);
        };
        let document = StoredDocument::decode(&bytes, limits)?;
        if document.identity().store() != self.snapshot_root().store_id()
            || document.identity().database() != self.identity().branch().database()
            || document.identity().collection() != collection.id()
            || document.identity().record() != id
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if let Some(identity) = document.schema() {
            let schema = self
                .schema_version(collection.id(), identity.version().get(), cancel)?
                .ok_or(CatalogError::Encoding)?;
            if schema.identity() != identity {
                return Err(CatalogError::Encoding.into());
            }
            if let Some(body) = document.body() {
                schema.definition().validate(body.value(), limits)?;
            }
        }
        Ok(Some(document))
    }
    pub(crate) fn prepare_document_body(
        &mut self,
        collection: &CollectionId,
        value: DocumentValue,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(DocumentBody, Option<SchemaIdentity>), TransactionError> {
        let schema = self.active_schema(collection, cancel)?;
        let (value, identity) = if let Some(schema) = schema {
            (
                schema.definition().prepare(value, limits)?,
                Some(schema.identity()),
            )
        } else {
            (value, None)
        };
        Ok((DocumentBody::new(value, limits)?, identity))
    }
    pub(crate) fn stage_document(
        &mut self,
        document: &StoredDocument,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<PendingDocumentWrite, TransactionError> {
        self.stage_document_lifecycle(document, limits, false, None, cancel)
    }
    pub(crate) fn stage_document_lifecycle(
        &mut self,
        document: &StoredDocument,
        limits: ValueLimits,
        allow_interval_change: bool,
        lifecycle_reason: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<PendingDocumentWrite, TransactionError> {
        let key = orven_catalog::RootKey::new(
            orven_catalog::RootKind::Collection,
            document.identity().collection().as_str(),
        )?;
        self.sync_lifecycle_document(document, allow_interval_change, lifecycle_reason, cancel)?;
        self.sync_state_document(document, cancel)?;
        self.stage_internal(
            &key,
            document.identity().record().as_str().as_bytes(),
            Some(&document.encode(limits)?),
            cancel,
        )?;
        Ok(PendingDocumentWrite {
            transaction: self.identity().id().clone(),
            branch: self.identity().branch().clone(),
            identity: document.identity().clone(),
            revision: document.revision(),
            schema: document.schema(),
        })
    }
    pub fn insert_document(
        mut self,
        collection: &CollectionId,
        id: Option<RecordId>,
        value: DocumentValue,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        limits.validate()?;
        let metadata = self.document_metadata(collection, cancel)?;
        let id = if let Some(id) = id {
            if self
                .read_stored_document(&metadata, &id, limits, cancel)?
                .is_some_and(|record| !record.is_deleted())
            {
                return Err(DocumentError::Conflict.into());
            }
            id
        } else {
            let mut chosen = None;
            for _ in 0..8 {
                let id = generate_record_id()?;
                if self
                    .read_stored_document(&metadata, &id, limits, cancel)?
                    .is_none()
                {
                    chosen = Some(id);
                    break;
                }
            }
            chosen.ok_or(DocumentError::Conflict)?
        };
        let (body, schema) = self.prepare_document_body(collection, value, limits, cancel)?;
        let identity = RecordIdentity::new(
            self.snapshot_root().store_id().clone(),
            self.identity().branch().database().clone(),
            collection.clone(),
            id,
        );
        let document = StoredDocument::new(identity, catalog_revision()?, schema, body);
        let pending = self.stage_document(&document, limits, cancel)?;
        Ok((self, pending))
    }
    pub fn replace_document(
        mut self,
        collection: &CollectionId,
        id: &RecordId,
        value: DocumentValue,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingDocumentWrite), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let previous = self
            .read_stored_document(&metadata, id, limits, cancel)?
            .filter(|record| !record.is_deleted())
            .ok_or(DocumentError::Missing)?;
        let (body, schema) = self.prepare_document_body(collection, value, limits, cancel)?;
        let document = StoredDocument::new(
            previous.identity().clone(),
            catalog_revision()?,
            schema,
            body,
        );
        let pending = self.stage_document(&document, limits, cancel)?;
        Ok((self, pending))
    }
}
