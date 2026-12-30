use crate::{Transaction, TransactionError, catalog::catalog_revision};
use orven_catalog::{
    CatalogError, CatalogName, DatabaseMetadata, database_key, directory_root_key,
};
use orven_core::{
    cancellation::CancellationToken, identifier::NamespaceId, page::PageReader,
    scope::DatabaseScope,
};

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn retire_database(
        mut self,
        scope: &DatabaseScope,
        cancel: &CancellationToken,
    ) -> Result<(Self, DatabaseMetadata), TransactionError> {
        self.check_directory()?;
        let record = self
            .database_record(scope, cancel)?
            .ok_or(CatalogError::Missing)?;
        let indexed = self
            .database(&scope.namespace, record.name(), cancel)?
            .ok_or(CatalogError::Missing)?;
        if indexed.scope() != scope {
            return Err(CatalogError::Encoding.into());
        }
        let retired = record.retired(catalog_revision()?)?;
        let tree = directory_root_key()?;
        self.stage(
            &tree,
            &database_key(&scope.namespace, scope.database.as_str(), false),
            Some(&retired.encode()?),
            cancel,
        )?;
        self.stage(
            &tree,
            &database_key(&scope.namespace, record.name().as_str(), true),
            None,
            cancel,
        )?;
        Ok((self, retired))
    }
    pub fn database_record(
        &mut self,
        scope: &DatabaseScope,
        cancel: &CancellationToken,
    ) -> Result<Option<DatabaseMetadata>, TransactionError> {
        self.check_directory()?;
        let record = self
            .metadata_bytes(
                &directory_root_key()?,
                &database_key(&scope.namespace, scope.database.as_str(), false),
                cancel,
            )?
            .map(|bytes| DatabaseMetadata::decode(&bytes))
            .transpose()?;
        if record.as_ref().is_some_and(|record| {
            record.scope() != scope
                || record.initial_catalog_root().store_id() != self.snapshot_root().store_id()
                || record.initial_catalog_root().page_size() != self.snapshot_root().page_size()
        }) {
            return Err(CatalogError::Encoding.into());
        }
        if record.is_some() && self.namespace(&scope.namespace, cancel)?.is_none() {
            return Err(CatalogError::Encoding.into());
        }
        Ok(record)
    }
    pub fn database(
        &mut self,
        namespace: &NamespaceId,
        name: &CatalogName,
        cancel: &CancellationToken,
    ) -> Result<Option<DatabaseMetadata>, TransactionError> {
        self.check_directory()?;
        let Some(bytes) = self.metadata_bytes(
            &directory_root_key()?,
            &database_key(namespace, name.as_str(), true),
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
                &DatabaseScope {
                    namespace: namespace.clone(),
                    database: id,
                },
                cancel,
            )?
            .ok_or(CatalogError::Encoding)?;
        if record.is_retired() || record.name() != name {
            return Err(CatalogError::Encoding.into());
        }
        Ok(Some(record))
    }
    pub fn create_database(
        mut self,
        namespace: &NamespaceId,
        name: CatalogName,
        cancel: &CancellationToken,
    ) -> Result<(Self, DatabaseMetadata), TransactionError> {
        self.check_directory()?;
        if self.namespace(namespace, cancel)?.is_none() {
            return Err(CatalogError::Missing.into());
        }
        if self.database(namespace, &name, cancel)?.is_some() {
            return Err(CatalogError::Duplicate.into());
        }
        let mut chosen = None;
        for _ in 0..8 {
            let entropy = catalog_revision()?.to_bytes();
            let id = format!("db_{:032x}", u128::from_be_bytes(entropy))
                .parse()
                .map_err(|_| CatalogError::Encoding)?;
            let scope = DatabaseScope {
                namespace: namespace.clone(),
                database: id,
            };
            if self.database_record(&scope, cancel)?.is_none() {
                chosen = Some(scope);
                break;
            }
        }
        let record = DatabaseMetadata::new(
            self.snapshot_root(),
            chosen.ok_or(CatalogError::Duplicate)?,
            name,
            catalog_revision()?,
            self.clock().effective_time(),
        )?;
        let tree = directory_root_key()?;
        self.stage(
            &tree,
            &database_key(namespace, record.scope().database.as_str(), false),
            Some(&record.encode()?),
            cancel,
        )?;
        self.stage(
            &tree,
            &database_key(namespace, record.name().as_str(), true),
            Some(record.scope().database.as_str().as_bytes()),
            cancel,
        )?;
        Ok((self, record))
    }
}
