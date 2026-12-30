use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchIdentity, CatalogEdit,
    catalog::{inline, name_key},
    validate_branch_name,
};

#[derive(Clone, Copy)]
pub enum BranchSelector<'a> {
    Id(&'a BranchIdentity),
    Name(&'a str),
}

impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn lookup(
        &self,
        database: &DatabaseScope,
        selector: BranchSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        cancel.check()?;
        if database != self.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let result = match selector {
            BranchSelector::Id(identity) => self.read_entry(identity, cancel),
            BranchSelector::Name(name) => {
                validate_branch_name(name)?;
                let Some(bytes) = inline(self.reader.lookup_root(
                    &self.root,
                    &name_key(name)?,
                    cancel,
                )?)?
                else {
                    if name == "main" && self.state.main.is_some() {
                        return Err(BranchError::InvalidEncoding);
                    }
                    return Ok(None);
                };
                let identity = BranchIdentity::from_bytes(
                    self.root.store_id().clone(),
                    self.root.database().clone(),
                    bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| BranchError::InvalidEncoding)?,
                )?;
                let entry = self
                    .read_entry(&identity, cancel)?
                    .ok_or(BranchError::InvalidEncoding)?;
                if entry.name() != name {
                    return Err(BranchError::InvalidEncoding);
                }
                Ok(Some(entry))
            }
        };
        result.map(|entry| entry.filter(|entry| entry.metadata().state().is_readable()))
    }
}

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn lookup(
        &mut self,
        database: &DatabaseScope,
        selector: BranchSelector<'_>,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        cancel.check()?;
        if database != self.tree.base().database() {
            return Err(BranchError::ScopeMismatch);
        }
        let result = match selector {
            BranchSelector::Id(identity) => self.read_entry(identity, cancel),
            BranchSelector::Name(name) => self.entry_by_name(name, cancel),
        };
        result.map(|entry| entry.filter(|entry| entry.metadata().state().is_readable()))
    }
}
