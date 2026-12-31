use crate::{Transaction, TransactionError, catalog::catalog_revision};
use orven_catalog::{
    CatalogError, CollectionSchema, CollectionSelector, schema_active_key, schema_root_key,
    schema_version_key,
};
use orven_core::{
    Revision, cancellation::CancellationToken, identifier::CollectionId, page::PageReader,
};
use orven_document::{SchemaDefinition, SchemaIdentity};

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn update_schema(
        mut self,
        collection: &CollectionId,
        expected: SchemaIdentity,
        definition: SchemaDefinition,
        cancel: &CancellationToken,
    ) -> Result<(Self, CollectionSchema), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self.document_metadata(collection, cancel)?;
        let current = self
            .active_schema(collection, cancel)?
            .ok_or(CatalogError::Missing)?;
        if current.identity() != expected {
            return Err(TransactionError::RevisionConflict {
                expected: Some(expected.revision()),
                observed: Some(current.identity().revision()),
            });
        }
        if !definition
            .compatibility_from(current.definition())
            .is_compatible()
        {
            return Err(orven_document::DocumentError::IncompatibleSchema.into());
        }
        if let Some(policy) = self.lifecycle_policy(collection, cancel)? {
            policy.validate_schema(&definition)?;
        }
        let schema = CollectionSchema::new(&metadata, definition, catalog_revision()?)?;
        self.stage_schema(&schema, true, cancel)?;
        Ok((self, schema))
    }
    pub fn schema_version(
        &mut self,
        collection: &CollectionId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<CollectionSchema>, TransactionError> {
        if !(1..=1024).contains(&version) {
            return Err(TransactionError::Limit);
        }
        self.collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let Some(bytes) = self.read_bytes(
            &schema_root_key()?,
            &schema_version_key(collection, version),
            131072,
            cancel,
        )?
        else {
            return Ok(None);
        };
        let schema = CollectionSchema::decode(&bytes)?;
        if schema.collection() != collection
            || schema.scope() != self.identity().branch().database()
            || schema.identity().version().get() != version
        {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(schema))
    }
    pub fn active_schema(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<CollectionSchema>, TransactionError> {
        self.collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let Some(bytes) = self.read_bytes(
            &schema_root_key()?,
            &schema_active_key(collection),
            24,
            cancel,
        )?
        else {
            return Ok(None);
        };
        let expected = decode_schema_pointer(&bytes)?;
        let version = expected.version().get();
        let schema = self
            .schema_version(collection, version, cancel)?
            .ok_or(CatalogError::Encoding)?;
        if schema.identity() != expected {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(schema))
    }
    pub(crate) fn stage_schema(
        &mut self,
        schema: &CollectionSchema,
        activate: bool,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if let Some(previous) = self.schema_version(
            schema.collection(),
            schema.identity().version().get(),
            cancel,
        )? && previous != *schema
        {
            return Err(CatalogError::Duplicate.into());
        }
        self.stage(
            &schema_root_key()?,
            &schema_version_key(schema.collection(), schema.identity().version().get()),
            Some(&schema.encode()?),
            cancel,
        )?;
        if activate {
            let mut pointer = schema.identity().version().get().to_le_bytes().to_vec();
            pointer.extend_from_slice(&schema.identity().revision().to_bytes());
            self.stage(
                &schema_root_key()?,
                &schema_active_key(schema.collection()),
                Some(&pointer),
                cancel,
            )?;
        }
        Ok(())
    }
    pub fn create_schema(
        mut self,
        collection: &CollectionId,
        definition: SchemaDefinition,
        cancel: &CancellationToken,
    ) -> Result<(Self, CollectionSchema), TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let metadata = self
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        if definition.version().get() != 1 || self.active_schema(collection, cancel)?.is_some() {
            return Err(CatalogError::Duplicate.into());
        }
        if !self
            .roots
            .get(&metadata.data_root_key()?)
            .ok_or(CatalogError::Encoding)?
            .local()
            .is_empty()
        {
            return Err(CatalogError::Duplicate.into());
        }
        let schema = CollectionSchema::new(&metadata, definition, catalog_revision()?)?;
        self.stage_schema(&schema, true, cancel)?;
        Ok((self, schema))
    }
}

pub(crate) fn decode_schema_pointer(bytes: &[u8]) -> Result<SchemaIdentity, TransactionError> {
    if bytes.len() != 24 {
        return Err(CatalogError::Encoding.into());
    }
    let version = u64::from_le_bytes(
        bytes
            .get(..8)
            .ok_or(CatalogError::Encoding)?
            .try_into()
            .map_err(|_| CatalogError::Encoding)?,
    );
    let revision = Revision::try_from(bytes.get(8..).ok_or(CatalogError::Encoding)?)
        .map_err(|_| CatalogError::Encoding)?;
    Ok(SchemaIdentity::new(version, revision)?)
}
