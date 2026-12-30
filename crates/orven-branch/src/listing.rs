use std::ops::Bound;

use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::{KeyRange, LeafValue, TraversalLimits, TreeRoot};

use super::{BranchCatalog, BranchCatalogEntry, BranchError, BranchIdentity, catalog::order_key};

pub const MAX_BRANCH_LIST_ENTRIES: usize = 1024;

#[derive(Clone, Debug)]
pub struct BranchListCursor {
    root: TreeRoot,
    after_order: u64,
}
impl BranchListCursor {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn after_order(&self) -> u64 {
        self.after_order
    }
}

#[derive(Debug)]
pub struct BranchPage {
    entries: Vec<BranchCatalogEntry>,
    next: Option<BranchListCursor>,
}
impl BranchPage {
    pub fn entries(&self) -> &[BranchCatalogEntry] {
        &self.entries
    }
    pub fn next_cursor(&self) -> Option<&BranchListCursor> {
        self.next.as_ref()
    }
    pub fn into_entries(self) -> Vec<BranchCatalogEntry> {
        self.entries
    }
}

impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn list(
        &self,
        database: &DatabaseScope,
        maximum_entries: usize,
        cursor: Option<&BranchListCursor>,
        cancel: &CancellationToken,
    ) -> Result<BranchPage, BranchError> {
        cancel.check()?;
        if database != self.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        if maximum_entries == 0 || maximum_entries > MAX_BRANCH_LIST_ENTRIES {
            return Err(BranchError::InvalidLimit);
        }
        if cursor.is_some_and(|cursor| !cursor.root.same_version(&self.root)) {
            return Err(BranchError::StaleCatalog);
        }
        if self.state.maximum_order == 0 {
            return Ok(BranchPage {
                entries: Vec::new(),
                next: None,
            });
        }
        let after = cursor.map(|cursor| order_key(cursor.after_order));
        let lower = after
            .as_ref()
            .map_or(Bound::Included(b"O".as_slice()), |key| {
                Bound::Excluded(key.as_slice())
            });
        let bounds = KeyRange::new(lower, Bound::Excluded(b"P"))?;
        let mut entries = Vec::new();
        entries.try_reserve_exact(maximum_entries + 1)?;
        for item in self
            .reader
            .range_bounded(
                &self.root,
                bounds,
                TraversalLimits::default(),
                cancel.clone(),
            )?
            .take(maximum_entries + 1)
        {
            cancel.check()?;
            let item = item?;
            if item.key.len() != 9 || item.key.first() != Some(&b'O') {
                return Err(BranchError::InvalidEncoding);
            }
            let order = u64::from_be_bytes(
                item.key
                    .get(1..)
                    .ok_or(BranchError::InvalidEncoding)?
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            );
            if order == 0 || order > self.state.maximum_order {
                return Err(BranchError::InvalidEncoding);
            }
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let identity = BranchIdentity::from_bytes(
                self.root.store_id().clone(),
                self.root.database().clone(),
                bytes.try_into().map_err(|_| BranchError::InvalidEncoding)?,
            )?;
            let entry = self
                .read_entry(&identity, cancel)?
                .ok_or(BranchError::InvalidEncoding)?;
            if entry.metadata().creation_order().get() != order {
                return Err(BranchError::InvalidEncoding);
            }
            entries.push(entry);
        }
        let next = if entries.len() > maximum_entries {
            entries.pop();
            Some(BranchListCursor {
                root: self.root.clone(),
                after_order: entries
                    .last()
                    .ok_or(BranchError::InvalidEncoding)?
                    .metadata()
                    .creation_order()
                    .get(),
            })
        } else {
            None
        };
        cancel.check()?;
        Ok(BranchPage { entries, next })
    }
}
