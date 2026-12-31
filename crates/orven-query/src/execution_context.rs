use crate::{ErrorCode, LanguageError, Script, Span, TargetKind};
use orven_catalog::CatalogName;
use orven_core::{
    cancellation::CancellationToken,
    identifier::{NamespaceId, StoreId},
};

pub struct ExecutionContext {
    store: StoreId,
    namespace: Option<NamespaceId>,
    database: Option<CatalogName>,
}
#[derive(Clone, Eq, PartialEq)]
pub struct ResourceName {
    store: StoreId,
    namespace: NamespaceId,
    database: CatalogName,
    branch: Option<String>,
    collection: Option<CatalogName>,
}
impl ResourceName {
    pub fn store(&self) -> &StoreId {
        &self.store
    }
    pub fn namespace(&self) -> &NamespaceId {
        &self.namespace
    }
    pub fn database(&self) -> &CatalogName {
        &self.database
    }
    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }
    pub fn collection(&self) -> Option<&CatalogName> {
        self.collection.as_ref()
    }
    fn same_branch(&self, other: &Self) -> bool {
        self.store == other.store
            && self.namespace == other.namespace
            && self.database == other.database
            && self.branch == other.branch
    }
}
pub struct NameResolution<'a, 'source> {
    pub(crate) script: &'a Script<'source>,
    names: Vec<ResourceName>,
}
impl NameResolution<'_, '_> {
    pub fn script(&self) -> &Script<'_> {
        self.script
    }
    pub fn get(&self, statement: usize) -> Option<&ResourceName> {
        if statement == 0 {
            None
        } else {
            self.names.get(statement - 1)
        }
    }
}
impl ExecutionContext {
    pub fn new(
        store: StoreId,
        namespace: Option<&str>,
        database: Option<&str>,
    ) -> Result<Self, LanguageError> {
        let namespace = namespace
            .map(|name| {
                CatalogName::new(name).map_err(|_| invalid())?;
                name.parse().map_err(|_| invalid())
            })
            .transpose()?;
        Ok(Self {
            store,
            namespace,
            database: database
                .map(CatalogName::new)
                .transpose()
                .map_err(|_| invalid())?,
        })
    }
    pub fn resolve<'a, 'source>(
        &self,
        script: &'a Script<'source>,
        cancel: &CancellationToken,
    ) -> Result<NameResolution<'a, 'source>, LanguageError> {
        let mut names = Vec::new();
        for (index, statement) in script.statements().iter().enumerate() {
            crate::lexer::check_cancel(cancel, statement.span().start())?;
            let name = self
                .resolve_name(statement)
                .map_err(|e| e.in_statement(index + 1))?;
            script.arena().budget.charge(1024, statement.span())?;
            script.arena().budget.reserve(
                &mut names,
                1,
                script.statements().len(),
                statement.span(),
            )?;
            names.push(name);
        }
        for (index, statement) in script.statements().iter().enumerate() {
            crate::lexer::check_cancel(cancel, statement.span().start())?;
            if let Some(handle) = statement.transaction_handle() {
                let handle = script.transaction(handle).ok_or_else(invalid)?;
                let current = names.get(index).ok_or_else(invalid)?;
                let begin = names
                    .get(handle.begin_statement() - 1)
                    .ok_or_else(invalid)?;
                if !current.same_branch(begin) {
                    return Err(
                        LanguageError::new(ErrorCode::TransactionScope, statement.span())
                            .in_statement(index + 1),
                    );
                }
            }
        }
        Ok(NameResolution { script, names })
    }
    fn resolve_name(&self, statement: &crate::Statement) -> Result<ResourceName, LanguageError> {
        let parts = statement.target().segments();
        let tail = match statement.operation().target_kind() {
            TargetKind::Database => 0,
            TargetKind::Branch => 1,
            TargetKind::Collection => 2,
        };
        let (namespace, database, rest) = if statement.target().is_relative() {
            (
                self.namespace.as_ref().ok_or_else(missing)?.clone(),
                self.database.as_ref().ok_or_else(missing)?.clone(),
                parts,
            )
        } else if parts.len() == tail + 2 {
            let ns = parts.first().ok_or_else(invalid)?.as_str();
            CatalogName::new(ns).map_err(|_| invalid())?;
            (
                ns.parse().map_err(|_| invalid())?,
                CatalogName::new(parts.get(1).ok_or_else(invalid)?.as_str())
                    .map_err(|_| invalid())?,
                parts.get(2..).ok_or_else(invalid)?,
            )
        } else {
            (
                self.namespace.as_ref().ok_or_else(missing)?.clone(),
                CatalogName::new(parts.first().ok_or_else(invalid)?.as_str())
                    .map_err(|_| invalid())?,
                parts.get(1..).ok_or_else(invalid)?,
            )
        };
        let branch = rest
            .first()
            .map(|name| {
                orven_branch::validate_branch_name(name.as_str()).map_err(|_| invalid())?;
                Ok::<_, LanguageError>(name.as_str().to_owned())
            })
            .transpose()?;
        let collection = rest
            .get(1)
            .map(|name| CatalogName::new(name.as_str()))
            .transpose()
            .map_err(|_| invalid())?;
        Ok(ResourceName {
            store: self.store.clone(),
            namespace,
            database,
            branch,
            collection,
        })
    }
}
fn invalid() -> LanguageError {
    LanguageError::new(ErrorCode::InvalidResource, Span::at(0, 0))
}
fn missing() -> LanguageError {
    LanguageError::new(ErrorCode::ContextMissing, Span::at(0, 0))
}
