use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::tree::{
    LookupValue, RangeEntry, RangeIter, TraversalLimits, TreeError, TreeReader, TreeRoot,
};

use super::{BranchError, CatalogRoots, RootKey, RootPin};

pub struct ScopedRoot<'pin> {
    pin: &'pin RootPin,
    root: TreeRoot,
}
pub struct PinnedRange<'pin, 'reader, 'source, R: PageReader + ?Sized> {
    pin: &'pin RootPin,
    range: RangeIter<'reader, 'source, R>,
}
impl<R: PageReader + ?Sized> Iterator for PinnedRange<'_, '_, '_, R> {
    type Item = Result<RangeEntry, TreeError>;
    fn next(&mut self) -> Option<Self::Item> {
        self.range.next()
    }
}
impl<R: PageReader + ?Sized> PinnedRange<'_, '_, '_, R> {
    pub fn reference(&self) -> &super::RootReference {
        self.pin.reference()
    }
}
impl RootPin {
    pub fn scoped<'pin>(
        &'pin self,
        database: &DatabaseScope,
    ) -> Result<ScopedRoot<'pin>, BranchError> {
        if database != self.root().database() {
            return Err(BranchError::ScopeMismatch);
        }
        Ok(ScopedRoot {
            pin: self,
            root: self.root().clone(),
        })
    }
    pub fn named_root<'pin, R: PageReader + ?Sized>(
        &'pin self,
        reader: &TreeReader<'_, R>,
        database: &DatabaseScope,
        key: &RootKey,
        cancel: &CancellationToken,
    ) -> Result<ScopedRoot<'pin>, BranchError> {
        self.scoped(database)?;
        let roots = CatalogRoots::load(reader, self.root(), cancel)?;
        let root = roots.get(key).cloned().ok_or(BranchError::BranchMissing)?;
        Ok(ScopedRoot { pin: self, root })
    }
}
impl<'pin> ScopedRoot<'pin> {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn lookup<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        database: &DatabaseScope,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<LookupValue>, BranchError> {
        if database != self.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        Ok(reader.lookup_root(&self.root, key, cancel)?)
    }
    pub fn range<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        reader: &'reader TreeReader<'source, R>,
        database: &DatabaseScope,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<PinnedRange<'pin, 'reader, 'source, R>, BranchError> {
        if database != self.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        Ok(PinnedRange {
            pin: self.pin,
            range: reader.range(&self.root, limits, cancel)?,
        })
    }
}
