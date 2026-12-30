use crate::{Transaction, TransactionError, catalog::catalog_revision};
use orven_catalog::{
    CatalogError, CatalogName, CollectionMetadata, collection_metadata_key,
    collection_metadata_root, collection_name_key, directory_scope,
};
use orven_core::{cancellation::CancellationToken, identifier::CollectionId, page::PageReader};
use orven_storage::tree::{LocalTreeRoot, TreeRoot};

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn retire_collection(
        mut self,
        id: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<(Self, CollectionMetadata), TransactionError> {
        self.ensure_document_writable(id, cancel)?;
        let record = self
            .collection(orven_catalog::CollectionSelector::Id(id), cancel)?
            .ok_or(CatalogError::Missing)?;
        let data_key = record.data_root_key()?;
        if self
            .write_set()
            .iter()
            .any(|entry| entry.root_key() == &data_key)
        {
            return Err(CatalogError::Duplicate.into());
        }
        for definition in self.indexes(id, cancel)? {
            self.remove_index_root(&definition)?;
            self.stage_internal(
                &orven_index::metadata_root()?,
                &definition.metadata_key()?,
                None,
                cancel,
            )?;
        }
        let retired = record.retired(catalog_revision()?)?;
        let tree = collection_metadata_root()?;
        self.stage(
            &tree,
            &collection_metadata_key(id),
            Some(&retired.encode()?),
            cancel,
        )?;
        self.stage(&tree, &collection_name_key(record.name()), None, cancel)?;
        let bytes = size_of::<orven_catalog::RootKey>() + data_key.name().len();
        if self.root_removals.len() >= 1024
            || self.tracked_bytes().saturating_add(bytes) > self.limits().maximum_bytes()
        {
            return Err(TransactionError::Limit);
        }
        self.root_removals.try_reserve_exact(1)?;
        self.root_removals.push(data_key.clone());
        self.write_bytes += bytes;
        self.roots.remove(&data_key).ok_or(CatalogError::Encoding)?;
        Ok((self, retired))
    }
    pub fn rename_collection(
        mut self,
        id: &CollectionId,
        name: CatalogName,
        cancel: &CancellationToken,
    ) -> Result<(Self, CollectionMetadata), TransactionError> {
        let record = self
            .collection(orven_catalog::CollectionSelector::Id(id), cancel)?
            .ok_or(CatalogError::Missing)?;
        let tree = collection_metadata_root()?;
        if self
            .metadata_bytes(&tree, &collection_name_key(&name), cancel)?
            .is_some()
        {
            return Err(CatalogError::Duplicate.into());
        }
        let renamed = record.renamed(name, catalog_revision()?)?;
        self.stage(&tree, &collection_name_key(record.name()), None, cancel)?;
        self.stage(
            &tree,
            &collection_name_key(renamed.name()),
            Some(id.as_str().as_bytes()),
            cancel,
        )?;
        self.stage(
            &tree,
            &collection_metadata_key(id),
            Some(&renamed.encode()?),
            cancel,
        )?;
        Ok((self, renamed))
    }
    pub(crate) fn check_document_database(&self) -> Result<(), TransactionError> {
        if self.identity().branch().database() == &directory_scope()? {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(())
    }
    pub(crate) fn collection_metadata(
        &mut self,
        id: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<CollectionMetadata>, TransactionError> {
        self.check_document_database()?;
        let record = self
            .metadata_bytes(
                &collection_metadata_root()?,
                &collection_metadata_key(id),
                cancel,
            )?
            .map(|bytes| CollectionMetadata::decode(&bytes))
            .transpose()?;
        if let Some(record) = &record
            && (record.id() != id
                || record.scope() != self.identity().branch().database()
                || self.roots.get(&record.data_root_key()?).is_some() == record.is_retired())
        {
            return Err(CatalogError::Encoding.into());
        }
        Ok(record)
    }
    pub fn collection(
        &mut self,
        selector: orven_catalog::CollectionSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<CollectionMetadata>, TransactionError> {
        self.check_document_database()?;
        let record = match selector {
            orven_catalog::CollectionSelector::Id(id) => self.collection_metadata(id, cancel)?,
            orven_catalog::CollectionSelector::Name(name) => {
                let Some(bytes) = self.metadata_bytes(
                    &collection_metadata_root()?,
                    &collection_name_key(name),
                    cancel,
                )?
                else {
                    return Ok(None);
                };
                let id = std::str::from_utf8(&bytes)
                    .map_err(|_| CatalogError::Encoding)?
                    .parse()
                    .map_err(|_| CatalogError::Encoding)?;
                let record = self
                    .collection_metadata(&id, cancel)?
                    .ok_or(CatalogError::Encoding)?;
                if record.name() != name || record.is_retired() {
                    return Err(CatalogError::Encoding.into());
                }
                Some(record)
            }
        };
        let Some(record) = record.filter(|record| !record.is_retired()) else {
            return Ok(None);
        };
        let index = self
            .metadata_bytes(
                &collection_metadata_root()?,
                &collection_name_key(record.name()),
                cancel,
            )?
            .ok_or(CatalogError::Encoding)?;
        if index != record.id().as_str().as_bytes() {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(record))
    }
    pub fn create_collection(
        mut self,
        name: CatalogName,
        cancel: &CancellationToken,
    ) -> Result<(Self, CollectionMetadata), TransactionError> {
        self.check_document_database()?;
        let tree = collection_metadata_root()?;
        if self
            .metadata_bytes(&tree, &collection_name_key(&name), cancel)?
            .is_some()
        {
            return Err(CatalogError::Duplicate.into());
        }
        let mut chosen = None;
        for _ in 0..8 {
            let entropy = catalog_revision()?.to_bytes();
            let id: CollectionId = format!("cl_{:032x}", u128::from_be_bytes(entropy))
                .parse()
                .map_err(|_| CatalogError::Encoding)?;
            let key =
                orven_catalog::RootKey::new(orven_catalog::RootKind::Collection, id.as_str())?;
            if self.collection_metadata(&id, cancel)?.is_none() && self.roots.get(&key).is_none() {
                chosen = Some(id);
                break;
            }
        }
        let record = CollectionMetadata::new(
            self.identity().branch().database().clone(),
            chosen.ok_or(CatalogError::Duplicate)?,
            name,
            catalog_revision()?,
            self.clock().effective_time(),
        )?;
        let root = TreeRoot::new(
            self.snapshot_root().store_id().clone(),
            self.snapshot_root().database().clone(),
            self.snapshot_root().page_size(),
            LocalTreeRoot::empty(),
        );
        self.roots.set(record.data_root_key()?, root)?;
        self.stage(
            &tree,
            &collection_metadata_key(record.id()),
            Some(&record.encode()?),
            cancel,
        )?;
        self.stage(
            &tree,
            &collection_name_key(record.name()),
            Some(record.id().as_str().as_bytes()),
            cancel,
        )?;
        Ok((self, record))
    }
}
