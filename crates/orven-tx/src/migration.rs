use crate::{
    CommitReceipt, DocumentScanLimits, Transaction, TransactionAccess, TransactionError,
    catalog::catalog_revision, document_scan::document_keys,
};
use orven_branch::BranchIdentity;
use orven_catalog::{CatalogError, CollectionSchema, schema_root_key};
use orven_core::{
    Revision,
    cancellation::CancellationToken,
    identifier::{CollectionId, RecordId, TransactionId},
    page::PageReader,
    value::DocumentValue as V,
};
use orven_document::{
    DocumentBody, DocumentError, SchemaDefinition, SchemaIdentity, StoredDocument, ValueLimits,
    decode_value, encode_value,
};
use std::collections::BTreeMap;

#[derive(Clone, PartialEq)]
struct MigrationState {
    id: Revision,
    target: SchemaIdentity,
    after: Option<RecordId>,
    migrated: u64,
}
pub struct MigrationToken {
    branch: BranchIdentity,
    collection: CollectionId,
    state: MigrationState,
}
impl MigrationToken {
    pub fn target(&self) -> SchemaIdentity {
        self.state.target
    }
    pub fn migrated(&self) -> u64 {
        self.state.migrated
    }
    pub fn after(&self) -> Option<&RecordId> {
        self.state.after.as_ref()
    }
}
pub struct PendingMigrationUnit {
    transaction: TransactionId,
    branch: BranchIdentity,
    collection: CollectionId,
    state: Option<MigrationState>,
    pub target: SchemaIdentity,
    pub examined: usize,
    pub migrated: usize,
    disposition: MigrationDisposition,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationDisposition {
    InProgress,
    Completed,
    CancelledWithPartialProgress,
}
pub struct MigrationUnitReceipt {
    pub resume: Option<MigrationToken>,
    pub target: SchemaIdentity,
    pub examined: usize,
    pub migrated: usize,
    pub disposition: MigrationDisposition,
}
fn migration_key(collection: &CollectionId) -> Vec<u8> {
    let mut key = vec![b'M'];
    key.extend_from_slice(collection.as_str().as_bytes());
    key
}
fn state_limits() -> ValueLimits {
    ValueLimits {
        maximum_bytes: 2048,
        maximum_nodes: 16,
        maximum_fields: 8,
        maximum_string_bytes: 128,
        maximum_binary_bytes: 16,
        maximum_working_bytes: 16384,
        ..ValueLimits::default()
    }
}
impl MigrationState {
    fn encode(&self) -> Result<Vec<u8>, DocumentError> {
        encode_value(
            &V::Object(BTreeMap::from([
                ("id".into(), V::Binary(self.id.to_bytes().to_vec())),
                ("version".into(), V::Unsigned(self.target.version().get())),
                (
                    "revision".into(),
                    V::Binary(self.target.revision().to_bytes().to_vec()),
                ),
                (
                    "after".into(),
                    self.after
                        .as_ref()
                        .map_or(V::Null, |id| V::String(id.as_str().into())),
                ),
                ("migrated".into(), V::Unsigned(self.migrated)),
            ])),
            state_limits(),
        )
    }
    fn decode(bytes: &[u8]) -> Result<Self, DocumentError> {
        let V::Object(fields) = decode_value(bytes, state_limits())? else {
            return Err(DocumentError::Encoding);
        };
        let (
            Some(V::Binary(id)),
            Some(V::Unsigned(version)),
            Some(V::Binary(revision)),
            Some(after),
            Some(V::Unsigned(migrated)),
        ) = (
            fields.get("id"),
            fields.get("version"),
            fields.get("revision"),
            fields.get("after"),
            fields.get("migrated"),
        )
        else {
            return Err(DocumentError::Encoding);
        };
        if fields.len() != 5 || *version > 1024 {
            return Err(DocumentError::Encoding);
        }
        let after = match after {
            V::Null => None,
            V::String(text) => Some(text.parse().map_err(|_| DocumentError::Encoding)?),
            _ => return Err(DocumentError::Encoding),
        };
        Ok(Self {
            id: Revision::try_from(id.as_slice()).map_err(|_| DocumentError::Encoding)?,
            target: SchemaIdentity::new(
                *version,
                Revision::try_from(revision.as_slice()).map_err(|_| DocumentError::Encoding)?,
            )?,
            after,
            migrated: *migrated,
        })
    }
}
impl PendingMigrationUnit {
    pub fn committed(
        &self,
        receipt: &CommitReceipt,
    ) -> Result<MigrationUnitReceipt, TransactionError> {
        if receipt.identity().id() != &self.transaction
            || receipt.identity().branch() != &self.branch
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let root = schema_root_key()?;
        let key = migration_key(&self.collection);
        let expected = self
            .state
            .as_ref()
            .map(MigrationState::encode)
            .transpose()?;
        let entry = receipt
            .changes()
            .ok_or(DocumentError::Missing)?
            .entries()
            .iter()
            .find(|entry| entry.root_key() == &root && entry.key() == key)
            .ok_or(DocumentError::Conflict)?;
        if entry.after() != expected.as_deref() {
            return Err(DocumentError::Conflict.into());
        }
        Ok(MigrationUnitReceipt {
            resume: self.state.clone().map(|state| MigrationToken {
                branch: self.branch.clone(),
                collection: self.collection.clone(),
                state,
            }),
            target: self.target,
            examined: self.examined,
            migrated: self.migrated,
            disposition: self.disposition,
        })
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn ensure_document_writable(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if self.access() != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        if self
            .read_bytes(
                &schema_root_key()?,
                &migration_key(collection),
                2048,
                cancel,
            )?
            .is_some()
        {
            return Err(DocumentError::Conflict.into());
        }
        Ok(())
    }
    pub fn schema_migration(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<MigrationToken>, TransactionError> {
        self.document_metadata(collection, cancel)?;
        let state = self
            .read_bytes(
                &schema_root_key()?,
                &migration_key(collection),
                2048,
                cancel,
            )?
            .map(|bytes| MigrationState::decode(&bytes))
            .transpose()?;
        Ok(state.map(|state| MigrationToken {
            branch: self.identity().branch().clone(),
            collection: collection.clone(),
            state,
        }))
    }
    fn check_migration_token(
        &mut self,
        token: &MigrationToken,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if token.branch != *self.identity().branch() {
            return Err(TransactionError::ScopeMismatch);
        }
        if !self.writes.is_empty() || !self.root_removals.is_empty() {
            return Err(DocumentError::Conflict.into());
        }
        let stored = self
            .schema_migration(&token.collection, cancel)?
            .ok_or(DocumentError::Missing)?;
        if stored.state != token.state {
            return Err(DocumentError::Conflict.into());
        }
        Ok(())
    }
    fn stage_migration_state(
        &mut self,
        collection: &CollectionId,
        target: SchemaIdentity,
        state: Option<MigrationState>,
        examined: usize,
        migrated: usize,
        cancel: &CancellationToken,
    ) -> Result<PendingMigrationUnit, TransactionError> {
        let bytes = state.as_ref().map(MigrationState::encode).transpose()?;
        self.stage(
            &schema_root_key()?,
            &migration_key(collection),
            bytes.as_deref(),
            cancel,
        )?;
        Ok(PendingMigrationUnit {
            disposition: if state.is_some() {
                MigrationDisposition::InProgress
            } else {
                MigrationDisposition::Completed
            },
            transaction: self.identity().id().clone(),
            branch: self.identity().branch().clone(),
            collection: collection.clone(),
            target,
            state,
            examined,
            migrated,
        })
    }
    pub fn start_schema_migration(
        mut self,
        collection: &CollectionId,
        expected: Option<SchemaIdentity>,
        definition: SchemaDefinition,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingMigrationUnit), TransactionError> {
        if !self.writes.is_empty() || !self.root_removals.is_empty() {
            return Err(DocumentError::Conflict.into());
        }
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let current = self
            .active_schema(collection, cancel)?
            .map(|schema| schema.identity());
        if expected != current {
            return Err(TransactionError::RevisionConflict {
                expected: expected.map(|value| value.revision()),
                observed: current.map(|value| value.revision()),
            });
        }
        if definition.version().get() <= current.map_or(0, |identity| identity.version().get())
            || definition.version().get() > 1024
        {
            return Err(DocumentError::IncompatibleSchema.into());
        }
        let schema = if let Some(existing) =
            self.schema_version(collection, definition.version().get(), cancel)?
        {
            if existing.definition() != &definition {
                return Err(DocumentError::Conflict.into());
            }
            existing
        } else {
            CollectionSchema::new(&metadata, definition, catalog_revision()?)?
        };
        self.stage_schema(&schema, false, cancel)?;
        let state = MigrationState {
            id: catalog_revision()?,
            target: schema.identity(),
            after: None,
            migrated: 0,
        };
        let pending =
            self.stage_migration_state(collection, schema.identity(), Some(state), 0, 0, cancel)?;
        Ok((self, pending))
    }
    pub fn migrate_schema_unit(
        mut self,
        token: &MigrationToken,
        limits: ValueLimits,
        scan: DocumentScanLimits,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingMigrationUnit), TransactionError> {
        limits.validate()?;
        scan.validate()?;
        self.check_migration_token(token, cancel)?;
        let metadata = self.document_metadata(&token.collection, cancel)?;
        let target = self
            .schema_version(
                &token.collection,
                token.state.target.version().get(),
                cancel,
            )?
            .ok_or(CatalogError::Encoding)?;
        if target.identity() != token.state.target {
            return Err(CatalogError::Encoding.into());
        }
        let keys = document_keys(
            self.reader,
            self.snapshot_root(),
            &metadata.data_root_key()?,
            token.state.after.as_ref(),
            scan,
            cancel,
        )?;
        let mut state = token.state.clone();
        let mut used = 0usize;
        let mut migrated = 0usize;
        for id in &keys.keys {
            cancel.check()?;
            let remaining = scan.maximum_bytes.saturating_sub(used).saturating_sub(1024);
            if remaining == 0 {
                return Err(TransactionError::Limit);
            }
            let bounded = ValueLimits {
                maximum_bytes: limits.maximum_bytes.min(remaining),
                ..limits
            };
            let document = self
                .read_stored_document(&metadata, id, bounded, cancel)?
                .ok_or(CatalogError::Encoding)?;
            used = used
                .saturating_add(
                    document
                        .body()
                        .map_or(0, |body| body.footprint().encoded_bytes),
                )
                .saturating_add(1024);
            state.after = Some(id.clone());
            if document.is_deleted() {
                continue;
            }
            if document
                .schema()
                .is_some_and(|identity| identity.version() > target.identity().version())
            {
                return Err(DocumentError::IncompatibleSchema.into());
            }
            let identity = document.identity().clone();
            let value = document
                .into_body()
                .ok_or(CatalogError::Encoding)?
                .into_value();
            let body = DocumentBody::new(target.definition().prepare(value, limits)?, limits)?;
            let document =
                StoredDocument::new(identity, catalog_revision()?, Some(target.identity()), body);
            self.stage_document(&document, limits, cancel)?;
            migrated += 1;
            state.migrated = state
                .migrated
                .checked_add(1)
                .ok_or(TransactionError::Limit)?;
        }
        if !keys.more {
            self.stage_schema(&target, true, cancel)?;
        }
        let pending = self.stage_migration_state(
            &token.collection,
            target.identity(),
            keys.more.then_some(state),
            keys.keys.len(),
            migrated,
            cancel,
        )?;
        Ok((self, pending))
    }
    pub fn cancel_schema_migration(
        mut self,
        token: &MigrationToken,
        cancel: &CancellationToken,
    ) -> Result<(Self, PendingMigrationUnit), TransactionError> {
        self.check_migration_token(token, cancel)?;
        let mut pending =
            self.stage_migration_state(&token.collection, token.state.target, None, 0, 0, cancel)?;
        pending.disposition = MigrationDisposition::CancelledWithPartialProgress;
        Ok((self, pending))
    }
}
