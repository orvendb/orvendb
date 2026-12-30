use crate::{Transaction, TransactionAccess, TransactionError};
use orven_catalog::{
    CatalogError, CatalogView, NamespaceMetadata, directory_root_key, directory_scope,
};
use orven_core::{
    Revision, cancellation::CancellationToken, identifier::NamespaceId, page::PageReader,
};
use orven_storage::tree::LookupValue;

pub(crate) fn catalog_revision() -> Result<Revision, TransactionError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)
        .map_err(|error| orven_core::Error::with_source(orven_core::ErrorKind::Io, error))?;
    Ok(Revision::from_bytes(bytes))
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn catalog(&self) -> CatalogView<'_, '_, R> {
        CatalogView::new(self.reader(), self.snapshot_root())
    }
    pub(crate) fn check_directory(&self) -> Result<(), TransactionError> {
        if self.identity().branch().database() != &directory_scope()? {
            return Err(TransactionError::ScopeMismatch);
        };
        Ok(())
    }
    pub(crate) fn metadata_bytes(
        &mut self,
        root: &orven_catalog::RootKey,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, TransactionError> {
        match self.read(root, key, cancel)?.value {
            None => Ok(None),
            Some(LookupValue::Inline(bytes)) if bytes.len() <= 2048 => Ok(Some(bytes.into_vec())),
            _ => Err(CatalogError::Encoding.into()),
        }
    }
    pub fn namespace(
        &mut self,
        id: &NamespaceId,
        cancel: &CancellationToken,
    ) -> Result<Option<NamespaceMetadata>, TransactionError> {
        self.check_directory()?;
        let record = self
            .metadata_bytes(&directory_root_key()?, &NamespaceMetadata::key(id), cancel)?
            .map(|bytes| NamespaceMetadata::decode(&bytes))
            .transpose()?;
        if record.as_ref().is_some_and(|record| record.id() != id) {
            return Err(CatalogError::Encoding.into());
        };
        Ok(record)
    }
    pub fn create_namespace(
        mut self,
        id: NamespaceId,
        cancel: &CancellationToken,
    ) -> Result<(Self, NamespaceMetadata), TransactionError> {
        self.check_directory()?;
        if self.access() != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        if self.namespace(&id, cancel)?.is_some() {
            return Err(CatalogError::Duplicate.into());
        }
        let record =
            NamespaceMetadata::new(id, catalog_revision()?, self.clock().effective_time())?;
        self.stage(
            &directory_root_key()?,
            &NamespaceMetadata::key(record.id()),
            Some(&record.encode()?),
            cancel,
        )?;
        Ok((self, record))
    }
}
