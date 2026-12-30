use crate::{DocumentSnapshot, TransactionError, document_snapshot::snapshot_bytes};
use orven_branch::BranchIdentity;
use orven_catalog::{CatalogError, schema_active_key, schema_root_key};
use orven_core::{
    Revision,
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
};
use orven_document::{RecordIdentity, SchemaIdentity, ValueLimits};
use orven_storage::tree::TreeRoot;

pub struct DocumentRevisionDiagnostics {
    pub identity: RecordIdentity,
    pub branch: BranchIdentity,
    pub snapshot: TreeRoot,
    pub revision: Revision,
    pub stored_schema: Option<SchemaIdentity>,
    pub active_schema: Option<SchemaIdentity>,
    pub deleted: bool,
    pub encoded_body_bytes: Option<usize>,
}
impl std::fmt::Debug for DocumentRevisionDiagnostics {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DocumentRevisionDiagnostics")
            .field("revision", &self.revision)
            .field("stored_schema", &self.stored_schema)
            .field("active_schema", &self.active_schema)
            .field("deleted", &self.deleted)
            .field("encoded_body_bytes", &self.encoded_body_bytes)
            .finish_non_exhaustive()
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn active_schema(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<orven_catalog::CollectionSchema>, TransactionError> {
        orven_catalog::CatalogView::new(self.reader, self.root())
            .collection(orven_catalog::CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let Some(bytes) = snapshot_bytes(
            self.reader,
            self.root(),
            &schema_root_key()?,
            &schema_active_key(collection),
            24,
            cancel,
        )?
        else {
            return Ok(None);
        };
        let identity = crate::schema::decode_schema_pointer(&bytes)?;
        let schema = self
            .schema_version(collection, identity.version().get(), cancel)?
            .ok_or(CatalogError::Encoding)?;
        if schema.identity() != identity {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(schema))
    }
    pub fn document_revision_diagnostics(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        limits: ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<Option<DocumentRevisionDiagnostics>, TransactionError> {
        let Some(document) = self.record(collection, id, limits, cancel)? else {
            return Ok(None);
        };
        let active_schema = self
            .active_schema(collection, cancel)?
            .map(|schema| schema.identity());
        Ok(Some(DocumentRevisionDiagnostics {
            identity: document.identity().clone(),
            branch: self.branch().clone(),
            snapshot: self.root().clone(),
            revision: document.revision(),
            stored_schema: document.schema(),
            active_schema,
            deleted: document.is_deleted(),
            encoded_body_bytes: document.body().map(|body| body.footprint().encoded_bytes),
        }))
    }
}
