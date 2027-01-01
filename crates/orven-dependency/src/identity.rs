use crate::{DependencyError, DependencyValue};
use orven_core::{
    identifier::{BranchId, StoreId},
    scope::DatabaseScope,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyScope {
    store: String,
    namespace: String,
    database: String,
    branch: String,
}
impl DependencyScope {
    pub fn new(
        store: &StoreId,
        database: &DatabaseScope,
        branch: &BranchId,
    ) -> Result<Self, DependencyError> {
        let scope = Self {
            store: store.as_str().into(),
            namespace: database.namespace.as_str().into(),
            database: database.database.as_str().into(),
            branch: branch.as_str().into(),
        };
        scope.validate()?;
        Ok(scope)
    }
    pub fn store(&self) -> &str {
        &self.store
    }
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
    pub fn database(&self) -> &str {
        &self.database
    }
    pub fn branch(&self) -> &str {
        &self.branch
    }
    pub fn same_database(&self, other: &Self) -> bool {
        self.store == other.store
            && self.namespace == other.namespace
            && self.database == other.database
    }
}
impl DependencyValue for DependencyScope {
    const FORMAT: &'static str = "ORVDEPSCOPE1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.store
            .parse::<StoreId>()
            .map_err(|_| DependencyError::Invalid)?;
        self.namespace
            .parse::<orven_core::identifier::NamespaceId>()
            .map_err(|_| DependencyError::Invalid)?;
        self.database
            .parse::<orven_core::identifier::DatabaseId>()
            .map_err(|_| DependencyError::Invalid)?;
        self.branch
            .parse::<BranchId>()
            .map_err(|_| DependencyError::Invalid)?;
        if self.branch.len() != 35
            || !self.branch.starts_with("br_")
            || !self.branch.as_bytes().get(3..).is_some_and(|v| {
                v.iter()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            })
        {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyId {
    scope: DependencyScope,
    name: String,
}
impl DependencyId {
    pub fn new(scope: DependencyScope, name: &str) -> Result<Self, DependencyError> {
        let id = Self {
            scope,
            name: name.into(),
        };
        id.validate()?;
        Ok(id)
    }
    pub fn scope(&self) -> &DependencyScope {
        &self.scope
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn rebind(&self, scope: DependencyScope) -> Result<Self, DependencyError> {
        self.validate()?;
        if !self.scope.same_database(&scope) {
            return Err(DependencyError::Scope);
        }
        Self::new(scope, &self.name)
    }
}
impl DependencyValue for DependencyId {
    const FORMAT: &'static str = "ORVDEPID1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.scope.validate()?;
        if self.name.is_empty()
            || self.name.len() > 64
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
