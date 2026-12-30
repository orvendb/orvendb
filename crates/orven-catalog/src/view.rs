use crate::{
    CatalogError, CatalogRoots, NamespaceMetadata, RootKey, directory_root_key, directory_scope,
};
use orven_core::{cancellation::CancellationToken, identifier::NamespaceId, page::PageReader};
use orven_storage::tree::{
    KeyRange, LeafValue, LookupValue, RangeMemoryLimits, TraversalLimits, TreeReader, TreeRoot,
};
use std::ops::Bound;

#[derive(Clone)]
pub struct CatalogCursor {
    root: TreeRoot,
    tree: RootKey,
    prefix: Vec<u8>,
    after: Vec<u8>,
}
pub struct CatalogPage<T> {
    pub(crate) entries: Vec<T>,
    pub(crate) next: Option<CatalogCursor>,
}
type EncodedCatalogPage = CatalogPage<(Vec<u8>, Vec<u8>)>;
impl<T> CatalogPage<T> {
    pub fn entries(&self) -> &[T] {
        &self.entries
    }
    pub fn next_cursor(&self) -> Option<&CatalogCursor> {
        self.next.as_ref()
    }
}
pub struct CatalogView<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    root: &'reader TreeRoot,
}
impl<'reader, 'source, R: PageReader + ?Sized> CatalogView<'reader, 'source, R> {
    pub fn new(reader: &'reader TreeReader<'source, R>, root: &'reader TreeRoot) -> Self {
        Self { reader, root }
    }
    pub fn root(&self) -> &TreeRoot {
        self.root
    }
    pub fn collection_record(
        &self,
        id: &orven_core::CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::CollectionMetadata>, CatalogError> {
        if self.root.database() == &directory_scope()? {
            return Err(CatalogError::Scope);
        }
        let record = self
            .read_record(
                &crate::collection_metadata_root()?,
                &crate::collection_metadata_key(id),
                cancel,
            )?
            .map(|bytes| crate::CollectionMetadata::decode(&bytes))
            .transpose()?;
        if let Some(record) = &record {
            if record.id() != id || record.scope() != self.root.database() {
                return Err(CatalogError::Encoding);
            }
            let root =
                CatalogRoots::lookup(self.reader, self.root, &record.data_root_key()?, cancel)?;
            if root.is_some() == record.is_retired() {
                return Err(CatalogError::Encoding);
            }
        }
        Ok(record)
    }
    pub fn collection(
        &self,
        selector: crate::CollectionSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::CollectionMetadata>, CatalogError> {
        let record = match selector {
            crate::CollectionSelector::Id(id) => self.collection_record(id, cancel)?,
            crate::CollectionSelector::Name(name) => {
                if self.root.database() == &directory_scope()? {
                    return Err(CatalogError::Scope);
                }
                let Some(bytes) = self.read_record(
                    &crate::collection_metadata_root()?,
                    &crate::collection_name_key(name),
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
                    .collection_record(&id, cancel)?
                    .ok_or(CatalogError::Encoding)?;
                if record.name() != name || record.is_retired() {
                    return Err(CatalogError::Encoding);
                }
                Some(record)
            }
        };
        let Some(record) = record.filter(|record| !record.is_retired()) else {
            return Ok(None);
        };
        let index = self
            .read_record(
                &crate::collection_metadata_root()?,
                &crate::collection_name_key(record.name()),
                cancel,
            )?
            .ok_or(CatalogError::Encoding)?;
        if index != record.id().as_str().as_bytes() {
            return Err(CatalogError::Encoding);
        }
        Ok(Some(record))
    }
    pub fn collection_root(
        &self,
        selector: crate::CollectionSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<TreeRoot>, CatalogError> {
        self.collection(selector, cancel)?
            .map(|record| {
                CatalogRoots::lookup(self.reader, self.root, &record.data_root_key()?, cancel)?
                    .ok_or(CatalogError::Encoding)
            })
            .transpose()
    }
    pub(crate) fn check_directory(&self) -> Result<(), CatalogError> {
        if self.root.database() == &directory_scope()? {
            Ok(())
        } else {
            Err(CatalogError::Scope)
        }
    }
    pub(crate) fn read_record(
        &self,
        tree: &RootKey,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, CatalogError> {
        cancel.check().map_err(CatalogError::Source)?;
        let Some(root) = CatalogRoots::lookup(self.reader, self.root, tree, cancel)? else {
            return Ok(None);
        };
        match self.reader.lookup_root(&root, key, cancel)? {
            None => Ok(None),
            Some(LookupValue::Inline(bytes)) if bytes.len() <= 2048 => Ok(Some(bytes.into_vec())),
            _ => Err(CatalogError::Encoding),
        }
    }
    pub fn namespace(
        &self,
        id: &NamespaceId,
        cancel: &CancellationToken,
    ) -> Result<Option<NamespaceMetadata>, CatalogError> {
        self.check_directory()?;
        let record = self
            .read_record(&directory_root_key()?, &NamespaceMetadata::key(id), cancel)?
            .map(|bytes| NamespaceMetadata::decode(&bytes))
            .transpose()?;
        if record.as_ref().is_some_and(|record| record.id() != id) {
            return Err(CatalogError::Encoding);
        };
        Ok(record)
    }
    pub fn database_record(
        &self,
        scope: &orven_core::scope::DatabaseScope,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::DatabaseMetadata>, CatalogError> {
        self.check_directory()?;
        let record = self
            .read_record(
                &directory_root_key()?,
                &crate::database_key(&scope.namespace, scope.database.as_str(), false),
                cancel,
            )?
            .map(|bytes| crate::DatabaseMetadata::decode(&bytes))
            .transpose()?;
        if record.as_ref().is_some_and(|record| {
            record.scope() != scope
                || record.initial_catalog_root().store_id() != self.root.store_id()
                || record.initial_catalog_root().page_size() != self.root.page_size()
        }) {
            return Err(CatalogError::Encoding);
        };
        if record.is_some() && self.namespace(&scope.namespace, cancel)?.is_none() {
            return Err(CatalogError::Encoding);
        }
        Ok(record)
    }
    pub fn database(
        &self,
        namespace: &NamespaceId,
        name: &crate::CatalogName,
        cancel: &CancellationToken,
    ) -> Result<Option<crate::DatabaseMetadata>, CatalogError> {
        self.check_directory()?;
        let Some(bytes) = self.read_record(
            &directory_root_key()?,
            &crate::database_key(namespace, name.as_str(), true),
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
            .database_record(
                &orven_core::scope::DatabaseScope {
                    namespace: namespace.clone(),
                    database: id,
                },
                cancel,
            )?
            .ok_or(CatalogError::Encoding)?;
        if record.is_retired() || record.name() != name {
            return Err(CatalogError::Encoding);
        };
        Ok(Some(record))
    }
    pub fn databases(
        &self,
        namespace: &NamespaceId,
        maximum: usize,
        cursor: Option<&CatalogCursor>,
        cancel: &CancellationToken,
    ) -> Result<CatalogPage<crate::DatabaseMetadata>, CatalogError> {
        self.check_directory()?;
        if self.namespace(namespace, cancel)?.is_none() {
            return Err(CatalogError::Missing);
        }
        let prefix = crate::database_prefix(namespace, true);
        let page = self.page(&directory_root_key()?, &prefix, maximum, cursor, cancel)?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(page.entries.len())?;
        for (key, bytes) in page.entries {
            let name = crate::CatalogName::new(
                std::str::from_utf8(key.get(prefix.len()..).ok_or(CatalogError::Encoding)?)
                    .map_err(|_| CatalogError::Encoding)?,
            )
            .map_err(|_| CatalogError::Encoding)?;
            let record = self
                .database(namespace, &name, cancel)?
                .ok_or(CatalogError::Encoding)?;
            if record.scope().database.as_str().as_bytes() != bytes {
                return Err(CatalogError::Encoding);
            }
            entries.push(record);
        }
        Ok(CatalogPage {
            entries,
            next: page.next,
        })
    }
    pub(crate) fn page(
        &self,
        tree: &RootKey,
        prefix: &[u8],
        maximum: usize,
        cursor: Option<&CatalogCursor>,
        cancel: &CancellationToken,
    ) -> Result<EncodedCatalogPage, CatalogError> {
        cancel.check().map_err(CatalogError::Source)?;
        if maximum == 0 || maximum > 256 {
            return Err(CatalogError::Limit);
        }
        if cursor.is_some_and(|cursor| {
            cursor.root != *self.root || cursor.tree != *tree || cursor.prefix != prefix
        }) {
            return Err(CatalogError::StaleCursor);
        }
        let Some(root) = CatalogRoots::lookup(self.reader, self.root, tree, cancel)? else {
            return Ok(CatalogPage {
                entries: Vec::new(),
                next: None,
            });
        };
        let prefix_range = KeyRange::prefix(prefix)?;
        let lower = cursor.map_or(Bound::Included(prefix), |cursor| {
            Bound::Excluded(cursor.after.as_slice())
        });
        let bounds = KeyRange::new(lower, prefix_range.upper_bound())?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(maximum + 1)?;
        for item in self
            .reader
            .range_bounded(&root, bounds, TraversalLimits::new(65536)?, cancel.clone())?
            .with_memory_limit(RangeMemoryLimits::new(1_048_576)?)?
            .take(maximum + 1)
        {
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(CatalogError::Encoding);
            };
            if bytes.len() > 2048 || !item.key.starts_with(prefix) {
                return Err(CatalogError::Encoding);
            };
            entries.push((item.key, bytes.to_vec()));
        }
        let next = if entries.len() > maximum {
            entries.pop();
            Some(CatalogCursor {
                root: self.root.clone(),
                tree: tree.clone(),
                prefix: prefix.to_vec(),
                after: entries.last().ok_or(CatalogError::Encoding)?.0.clone(),
            })
        } else {
            None
        };
        Ok(CatalogPage { entries, next })
    }
    pub fn collections(
        &self,
        maximum: usize,
        cursor: Option<&CatalogCursor>,
        cancel: &CancellationToken,
    ) -> Result<CatalogPage<crate::CollectionMetadata>, CatalogError> {
        if self.root.database() == &directory_scope()? {
            return Err(CatalogError::Scope);
        }
        let page = self.page(
            &crate::collection_metadata_root()?,
            b"c",
            maximum,
            cursor,
            cancel,
        )?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(page.entries.len())?;
        for (key, bytes) in page.entries {
            let name = crate::CatalogName::new(
                std::str::from_utf8(key.get(1..).ok_or(CatalogError::Encoding)?)
                    .map_err(|_| CatalogError::Encoding)?,
            )
            .map_err(|_| CatalogError::Encoding)?;
            let record = self
                .collection(crate::CollectionSelector::Name(&name), cancel)?
                .ok_or(CatalogError::Encoding)?;
            if record.id().as_str().as_bytes() != bytes {
                return Err(CatalogError::Encoding);
            }
            entries.push(record);
        }
        Ok(CatalogPage {
            entries,
            next: page.next,
        })
    }
    pub fn namespaces(
        &self,
        maximum: usize,
        cursor: Option<&CatalogCursor>,
        cancel: &CancellationToken,
    ) -> Result<CatalogPage<NamespaceMetadata>, CatalogError> {
        self.check_directory()?;
        let page = self.page(&directory_root_key()?, b"N", maximum, cursor, cancel)?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(page.entries.len())?;
        for (key, bytes) in page.entries {
            let record = NamespaceMetadata::decode(&bytes)?;
            if key != NamespaceMetadata::key(record.id()) {
                return Err(CatalogError::Encoding);
            };
            entries.push(record)
        }
        Ok(CatalogPage {
            entries,
            next: page.next,
        })
    }
}
