use crate::{Transaction, TransactionAccess, TransactionError, catalog::catalog_revision};
use orven_core::{CollectionId, Revision, cancellation::CancellationToken, page::PageReader};
use orven_index::{
    IndexDefinition, IndexError, IndexField, IndexSnapshot, MAXIMUM_INDEXES, metadata_key,
    metadata_prefix, metadata_root,
};
use orven_storage::tree::{LocalTreeRoot, TreeRoot};

#[derive(Clone, Copy, Debug)]
pub struct IndexBuildProgress {
    pub examined: u64,
    pub indexed: u64,
    pub generation: Revision,
    pub complete: bool,
}
pub struct IndexCreate<'a> {
    pub name: &'a str,
    pub fields: Vec<IndexField>,
    pub unique: bool,
    pub sparse: bool,
}

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn indexes(
        &mut self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Vec<IndexDefinition>, TransactionError> {
        self.document_metadata(collection, cancel)?;
        let mut definitions = if orven_catalog::CatalogView::new(self.reader, self.snapshot_root())
            .collection(orven_catalog::CollectionSelector::Id(collection), cancel)?
            .is_some()
        {
            IndexSnapshot::new(self.reader, self.snapshot_root()).definitions(collection, cancel)?
        } else {
            Vec::new()
        };
        let prefix = metadata_prefix(collection);
        let tree = metadata_root()?;
        for entry in self
            .writes
            .iter()
            .filter(|entry| entry.root_key() == &tree && entry.key().starts_with(&prefix))
        {
            let name = std::str::from_utf8(
                entry
                    .key()
                    .get(prefix.len()..)
                    .ok_or(IndexError::Encoding)?,
            )
            .map_err(|_| IndexError::Encoding)?;
            definitions.retain(|d| d.name() != name);
            if let Some(bytes) = entry.after() {
                let definition = IndexDefinition::decode(bytes)?;
                if definition.collection()? != *collection || definition.name() != name {
                    return Err(IndexError::Encoding.into());
                }
                definitions.try_reserve(1)?;
                definitions.push(definition);
            }
        }
        if definitions.len() > MAXIMUM_INDEXES {
            return Err(IndexError::Limit.into());
        }
        definitions.sort_by(|a, b| a.name().cmp(b.name()));
        for definition in &definitions {
            if self.roots.get(&definition.root_key()?).is_none() {
                return Err(IndexError::Encoding.into());
            }
        }
        Ok(definitions)
    }
    pub fn index(
        &mut self,
        collection: &CollectionId,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<IndexDefinition>, TransactionError> {
        metadata_key(collection, name)?;
        Ok(self
            .indexes(collection, cancel)?
            .into_iter()
            .find(|d| d.name() == name))
    }
    pub(crate) fn remove_index_root(
        &mut self,
        definition: &IndexDefinition,
    ) -> Result<(), TransactionError> {
        let key = definition.root_key()?;
        let bytes = size_of::<orven_catalog::RootKey>() + key.name().len();
        if self.root_removals.len() >= 1024
            || self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes()
        {
            return Err(TransactionError::Limit);
        }
        if self.writes.iter().any(|entry| entry.root_key() == &key) {
            return Err(IndexError::Definition.into());
        }
        self.root_removals.try_reserve(1)?;
        self.root_removals.push(key.clone());
        self.write_bytes += bytes;
        self.roots.remove(&key).ok_or(IndexError::Encoding)?;
        Ok(())
    }
    pub fn drop_index(
        mut self,
        collection: &CollectionId,
        name: &str,
        expected: Revision,
        cancel: &CancellationToken,
    ) -> Result<Self, TransactionError> {
        self.ensure_document_writable(collection, cancel)?;
        let definition = self
            .index(collection, name, cancel)?
            .ok_or(IndexError::Missing)?;
        if definition.generation()? != expected {
            return Err(IndexError::StaleGeneration.into());
        }
        self.remove_index_root(&definition)?;
        self.stage_internal(&metadata_root()?, &definition.metadata_key()?, None, cancel)?;
        Ok(self)
    }
    pub fn create_index(
        self,
        collection: &CollectionId,
        request: IndexCreate<'_>,
        cancel: &CancellationToken,
        progress: impl FnMut(IndexBuildProgress),
    ) -> Result<(Self, IndexDefinition), TransactionError> {
        let definition = IndexDefinition::new(
            collection,
            request.name,
            catalog_revision()?,
            request.fields,
            request.unique,
            request.sparse,
        )?;
        self.build_index(definition, false, cancel, progress)
    }
    pub fn rebuild_index(
        mut self,
        collection: &CollectionId,
        name: &str,
        expected: Revision,
        cancel: &CancellationToken,
        progress: impl FnMut(IndexBuildProgress),
    ) -> Result<(Self, IndexDefinition), TransactionError> {
        let old = self
            .index(collection, name, cancel)?
            .ok_or(IndexError::Missing)?;
        if old.generation()? != expected {
            return Err(IndexError::StaleGeneration.into());
        }
        let definition = IndexDefinition::new(
            collection,
            name,
            catalog_revision()?,
            old.fields().to_vec(),
            old.unique(),
            old.sparse(),
        )?;
        self.build_index(definition, true, cancel, progress)
    }
    fn build_index(
        mut self,
        definition: IndexDefinition,
        replacing: bool,
        cancel: &CancellationToken,
        mut progress: impl FnMut(IndexBuildProgress),
    ) -> Result<(Self, IndexDefinition), TransactionError> {
        if self.access != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        if self
            .writes
            .iter()
            .any(|entry| entry.root_key().kind() == orven_catalog::RootKind::Collection)
        {
            return Err(IndexError::Definition.into());
        }
        let collection = definition.collection()?;
        self.ensure_document_writable(&collection, cancel)?;
        let metadata = self.document_metadata(&collection, cancel)?;
        let old = self.index(&collection, definition.name(), cancel)?;
        if old.is_some() != replacing {
            return Err(IndexError::Definition.into());
        }
        if !replacing && self.indexes(&collection, cancel)?.len() >= MAXIMUM_INDEXES {
            return Err(IndexError::Limit.into());
        }
        let root_key = definition.root_key()?;
        if self.roots.get(&root_key).is_some() {
            return Err(IndexError::Definition.into());
        }
        self.roots.set(
            root_key.clone(),
            TreeRoot::new(
                self.snapshot_root().store_id().clone(),
                self.snapshot_root().database().clone(),
                self.snapshot_root().page_size(),
                LocalTreeRoot::empty(),
            ),
        )?;
        let mut state = IndexBuildProgress {
            examined: 0,
            indexed: 0,
            generation: definition.generation()?,
            complete: false,
        };
        progress(state);
        let mut after = None;
        let existing = self
            .catalog()
            .collection(orven_catalog::CollectionSelector::Id(&collection), cancel)?
            .is_some();
        loop {
            if !existing {
                break;
            }
            let keys = crate::document_scan::document_keys(
                self.reader,
                self.snapshot_root(),
                &metadata.data_root_key()?,
                after.as_ref(),
                crate::DocumentScanLimits::default(),
                cancel,
            )?;
            for id in &keys.keys {
                cancel.check()?;
                let document = self
                    .read_stored_document(
                        &metadata,
                        id,
                        crate::index_maintenance::index_value_limits(),
                        cancel,
                    )?
                    .ok_or(IndexError::Mismatch)?;
                state.examined += 1;
                if let Some(values) = definition.values_key(&document)? {
                    let key = definition.entry_key(&values, id)?;
                    if definition.unique()
                        && self.read_bytes(&root_key, &key, 256, cancel)?.is_some()
                    {
                        return Err(IndexError::Unique.into());
                    }
                    self.stage_internal(&root_key, &key, Some(id.as_str().as_bytes()), cancel)?;
                    state.indexed += 1;
                }
                progress(state);
            }
            after = keys.keys.last().cloned();
            if !keys.more {
                break;
            }
        }
        if let Some(old) = old {
            self.remove_index_root(&old)?;
        }
        self.stage_internal(
            &metadata_root()?,
            &definition.metadata_key()?,
            Some(&definition.encode()?),
            cancel,
        )?;
        state.complete = true;
        progress(state);
        Ok((self, definition))
    }
}
