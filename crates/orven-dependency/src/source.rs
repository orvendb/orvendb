use crate::{DependencyError, DependencyScope, DependencyValue};
use orven_core::{RecordReference, Revision};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyRecord {
    scope: DependencyScope,
    collection: String,
    record: String,
}
impl DependencyRecord {
    pub fn new(
        scope: DependencyScope,
        reference: &RecordReference,
    ) -> Result<Self, DependencyError> {
        if scope.store() != reference.store().as_str()
            || scope.namespace() != reference.database().namespace.as_str()
            || scope.database() != reference.database().database.as_str()
        {
            return Err(DependencyError::Scope);
        }
        let record = Self {
            scope,
            collection: reference.collection().as_str().into(),
            record: reference.record().as_str().into(),
        };
        record.validate()?;
        Ok(record)
    }
    pub fn validate_scope(&self, scope: &DependencyScope) -> Result<(), DependencyError> {
        self.validate()?;
        if self.scope() != scope {
            return Err(DependencyError::Scope);
        }
        Ok(())
    }
    pub fn scope(&self) -> &DependencyScope {
        &self.scope
    }
    pub fn collection(&self) -> &str {
        &self.collection
    }
    pub fn record(&self) -> &str {
        &self.record
    }
    pub fn reference(&self) -> Result<RecordReference, DependencyError> {
        RecordReference::parse_parts(
            self.scope.store(),
            self.scope.namespace(),
            self.scope.database(),
            &self.collection,
            &self.record,
        )
        .map_err(|_| DependencyError::Invalid)
    }
    pub fn rebind(&self, scope: DependencyScope) -> Result<Self, DependencyError> {
        self.validate()?;
        if !self.scope.same_database(&scope) {
            return Err(DependencyError::Scope);
        }
        Self::new(scope, &self.reference()?)
    }
}
impl DependencyValue for DependencyRecord {
    const FORMAT: &'static str = "ORVDEPRECORD1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.scope.validate()?;
        self.reference()?;
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencySource {
    pub record: DependencyRecord,
    pub expected_revision: Option<[u8; 16]>,
}
impl DependencySource {
    pub fn new(
        record: DependencyRecord,
        expected: Option<Revision>,
    ) -> Result<Self, DependencyError> {
        let source = Self {
            record,
            expected_revision: expected.map(Revision::to_bytes),
        };
        source.validate()?;
        Ok(source)
    }
    pub fn required_revision(&self) -> Option<Revision> {
        self.expected_revision.map(Revision::from_bytes)
    }
}
impl DependencyValue for DependencySource {
    const FORMAT: &'static str = "ORVDEPSOURCE1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.record.validate()?;
        if self.expected_revision == Some([0; 16]) {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
