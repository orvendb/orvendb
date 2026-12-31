use crate::{
    IndexBounds, IndexDefinition, IndexError, metadata_key, metadata_prefix, metadata_root,
};
use orven_catalog::{CatalogRoots, CatalogView, CollectionSelector};
use orven_core::{
    CollectionId, RecordId, Revision, cancellation::CancellationToken, page::PageReader,
};
use orven_storage::tree::{
    KeyRange, LeafValue, LookupValue, TraversalLimits, TreeReader, TreeRoot,
};

pub const MAXIMUM_INDEXES: usize = 64;
#[derive(Clone)]
pub struct IndexCursor {
    snapshot: TreeRoot,
    definition: IndexDefinition,
    bounds: IndexBounds,
    after: Vec<u8>,
}
#[derive(Clone, Copy)]
pub struct IndexScanLimits {
    pub maximum_entries: usize,
    pub maximum_pages: u64,
}
pub struct IndexEntry {
    pub key: Vec<u8>,
    pub record: RecordId,
}
pub struct IndexPage {
    pub entries: Vec<IndexEntry>,
    pub next: Option<IndexCursor>,
}
pub struct IndexSnapshot<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    root: &'reader TreeRoot,
}
impl<'reader, 'source, R: PageReader + ?Sized> IndexSnapshot<'reader, 'source, R> {
    pub fn new(reader: &'reader TreeReader<'source, R>, root: &'reader TreeRoot) -> Self {
        Self { reader, root }
    }
    pub fn root(&self) -> &TreeRoot {
        self.root
    }
    pub fn reader(&self) -> &'reader TreeReader<'source, R> {
        self.reader
    }
    fn check_collection(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<(), IndexError> {
        CatalogView::new(self.reader, self.root)
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(IndexError::Missing)?;
        Ok(())
    }
    pub fn definition(
        &self,
        collection: &CollectionId,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<IndexDefinition>, IndexError> {
        self.check_collection(collection, cancel)?;
        let key = metadata_key(collection, name)?;
        let Some(root) = CatalogRoots::lookup(self.reader, self.root, &metadata_root()?, cancel)?
        else {
            return Ok(None);
        };
        let Some(LookupValue::Inline(bytes)) = self.reader.lookup_root(&root, &key, cancel)? else {
            if self.reader.lookup_root(&root, &key, cancel)?.is_some() {
                return Err(IndexError::Encoding);
            }
            return Ok(None);
        };
        let definition = IndexDefinition::decode(&bytes)?;
        if definition.collection()? != *collection
            || definition.name() != name
            || CatalogRoots::lookup(self.reader, self.root, &definition.root_key()?, cancel)?
                .is_none()
        {
            return Err(IndexError::Encoding);
        }
        Ok(Some(definition))
    }
    pub fn definitions(
        &self,
        collection: &CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Vec<IndexDefinition>, IndexError> {
        self.check_collection(collection, cancel)?;
        let Some(root) = CatalogRoots::lookup(self.reader, self.root, &metadata_root()?, cancel)?
        else {
            return Ok(Vec::new());
        };
        let prefix = metadata_prefix(collection);
        let mut definitions = Vec::new();
        for entry in self
            .reader
            .range_prefix(&root, &prefix, TraversalLimits::new(65536)?, cancel.clone())?
            .take(MAXIMUM_INDEXES + 1)
        {
            let entry = entry?;
            if definitions.len() >= MAXIMUM_INDEXES {
                return Err(IndexError::Limit);
            }
            let LeafValue::Inline(bytes) = entry.value.as_value() else {
                return Err(IndexError::Encoding);
            };
            let definition = IndexDefinition::decode(bytes)?;
            if definition.collection()? != *collection
                || definition.metadata_key()? != entry.key
                || CatalogRoots::lookup(self.reader, self.root, &definition.root_key()?, cancel)?
                    .is_none()
            {
                return Err(IndexError::Encoding);
            }
            definitions.try_reserve(1)?;
            definitions.push(definition);
        }
        Ok(definitions)
    }
    pub fn checked_root(
        &self,
        definition: &IndexDefinition,
        cancel: &CancellationToken,
    ) -> Result<TreeRoot, IndexError> {
        if self
            .definition(&definition.collection()?, definition.name(), cancel)?
            .as_ref()
            != Some(definition)
        {
            return Err(IndexError::StaleGeneration);
        }
        CatalogRoots::lookup(self.reader, self.root, &definition.root_key()?, cancel)?
            .ok_or(IndexError::Encoding)
    }
    pub fn scan(
        &self,
        definition: &IndexDefinition,
        bounds: &IndexBounds,
        maximum: usize,
        cursor: Option<&IndexCursor>,
        cancel: &CancellationToken,
    ) -> Result<IndexPage, IndexError> {
        self.scan_bounded(
            definition,
            bounds,
            IndexScanLimits {
                maximum_entries: maximum,
                maximum_pages: 65536,
            },
            cursor,
            cancel,
        )
    }
    pub fn scan_bounded(
        &self,
        definition: &IndexDefinition,
        bounds: &IndexBounds,
        limits: IndexScanLimits,
        cursor: Option<&IndexCursor>,
        cancel: &CancellationToken,
    ) -> Result<IndexPage, IndexError> {
        let maximum = limits.maximum_entries;
        if limits.maximum_pages == 0 || limits.maximum_pages > 65536 {
            return Err(IndexError::Limit);
        }
        if maximum == 0 || maximum > 256 {
            return Err(IndexError::Limit);
        }
        bounds.check_generation(definition)?;
        let root = self.checked_root(definition, cancel)?;
        if cursor.is_some_and(|c| {
            c.snapshot != *self.root || c.definition != *definition || c.bounds != *bounds
        }) {
            return Err(IndexError::StaleCursor);
        }
        let range = match cursor {
            Some(c) => bounds.after(&c.after)?,
            None => bounds.key_range()?,
        };
        let mut entries = Vec::new();
        entries.try_reserve_exact(maximum + 1)?;
        for entry in self
            .reader
            .range_bounded(
                &root,
                range,
                TraversalLimits::new(limits.maximum_pages)?,
                cancel.clone(),
            )?
            .take(maximum + 1)
        {
            let entry = entry?;
            let LeafValue::Inline(bytes) = entry.value.as_value() else {
                return Err(IndexError::Encoding);
            };
            let record = std::str::from_utf8(bytes)
                .map_err(|_| IndexError::Encoding)?
                .parse()
                .map_err(|_| IndexError::Encoding)?;
            entries.push(IndexEntry {
                key: entry.key,
                record,
            });
        }
        let next = if entries.len() > maximum {
            entries.pop();
            Some(IndexCursor {
                snapshot: self.root.clone(),
                definition: definition.clone(),
                bounds: bounds.clone(),
                after: entries.last().ok_or(IndexError::Encoding)?.key.clone(),
            })
        } else {
            None
        };
        Ok(IndexPage { entries, next })
    }
    pub fn generation(
        &self,
        collection: &CollectionId,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<Revision>, IndexError> {
        self.definition(collection, name, cancel)?
            .map(|d| d.generation())
            .transpose()
    }
    pub fn raw_entries(
        &self,
        definition: &IndexDefinition,
        cancel: &CancellationToken,
    ) -> Result<u64, IndexError> {
        let root = self.checked_root(definition, cancel)?;
        Ok(self
            .reader
            .tree_statistics(&root, TraversalLimits::new(65536)?, cancel)?
            .logical_entries())
    }
    pub fn all_range() -> KeyRange {
        KeyRange::all()
    }
}
