use crate::{DocumentScanLimits, DocumentSnapshot, TransactionError, document_scan::document_keys};
use orven_branch::BranchIdentity;
use orven_catalog::{CatalogError, CatalogView, CollectionSelector};
use orven_core::{
    ErrorKind,
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId},
    page::PageReader,
};
use orven_document::{DocumentError, SchemaDefinition, ValueLimits, encode_value};
use orven_storage::tree::TreeRoot;

pub struct MigrationPreviewCursor {
    branch: BranchIdentity,
    root: TreeRoot,
    collection: CollectionId,
    definition: Vec<u8>,
    after: RecordId,
}
pub struct MigrationValidationFailure {
    pub record: RecordId,
    pub kind: ErrorKind,
}
pub struct MigrationPreview {
    pub branch: BranchIdentity,
    pub root: TreeRoot,
    pub examined: usize,
    pub active_documents: usize,
    pub affected_documents: usize,
    pub failures: Vec<MigrationValidationFailure>,
    pub next: Option<MigrationPreviewCursor>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn preview_schema_migration(
        &self,
        collection: &CollectionId,
        definition: &SchemaDefinition,
        cursor: Option<&MigrationPreviewCursor>,
        limits: ValueLimits,
        scan: DocumentScanLimits,
        cancel: &CancellationToken,
    ) -> Result<MigrationPreview, TransactionError> {
        limits.validate()?;
        scan.validate()?;
        let encoded = definition.encode()?;
        if let Some(cursor) = cursor
            && (cursor.branch != *self.branch()
                || !cursor.root.same_version(self.root())
                || cursor.collection != *collection
                || cursor.definition != encoded)
        {
            return Err(DocumentError::Conflict.into());
        }
        let metadata = CatalogView::new(self.reader, self.root())
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let page = document_keys(
            self.reader,
            self.root(),
            &metadata.data_root_key()?,
            cursor.map(|cursor| &cursor.after),
            scan,
            cancel,
        )?;
        let mut report = MigrationPreview {
            branch: self.branch().clone(),
            root: self.root().clone(),
            examined: 0,
            active_documents: 0,
            affected_documents: 0,
            failures: Vec::new(),
            next: None,
        };
        report.failures.try_reserve_exact(page.keys.len())?;
        let mut used = 0usize;
        for id in &page.keys {
            cancel.check()?;
            let remaining = scan.maximum_bytes.saturating_sub(used).saturating_sub(1024);
            if remaining == 0 {
                return Err(TransactionError::Limit);
            }
            let bounded = ValueLimits {
                maximum_bytes: limits.maximum_bytes.min(remaining),
                ..limits
            };
            let record = self
                .record(collection, id, bounded, cancel)?
                .ok_or(CatalogError::Encoding)?;
            used = used
                .saturating_add(
                    record
                        .body()
                        .map_or(0, |body| body.footprint().encoded_bytes),
                )
                .saturating_add(1024);
            report.examined += 1;
            if record.is_deleted() {
                continue;
            }
            report.active_documents += 1;
            let before = record
                .body()
                .ok_or(CatalogError::Encoding)?
                .encode(limits)?;
            let source_version = record.schema().map(|schema| schema.version());
            let value = record
                .into_body()
                .ok_or(CatalogError::Encoding)?
                .into_value();
            match definition.prepare(value, limits) {
                Ok(value) => {
                    let after = encode_value(&value, limits)?;
                    if before != after || source_version != Some(definition.version()) {
                        report.affected_documents += 1;
                    }
                }
                Err(error @ DocumentError::Validation(_)) => {
                    report.affected_documents += 1;
                    report.failures.push(MigrationValidationFailure {
                        record: id.clone(),
                        kind: error.kind(),
                    });
                }
                Err(error) => return Err(error.into()),
            }
        }
        if page.more {
            report.next = Some(MigrationPreviewCursor {
                branch: self.branch().clone(),
                root: self.root().clone(),
                collection: collection.clone(),
                definition: encoded,
                after: page.keys.last().ok_or(CatalogError::Encoding)?.clone(),
            });
        }
        Ok(report)
    }
}
