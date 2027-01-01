use crate::{
    DependencyError, DependencyId, DependencyInvalidation, DependencyPolicyVersion,
    DependencyRecord, DependencyScope, DependencyValue,
};
use orven_core::{Revision, value::DocumentValue};
use orven_index::{IndexBounds, IndexDefinition};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DependencyIndexValue(Vec<u8>);
impl DependencyIndexValue {
    pub fn new(value: &DocumentValue) -> Result<Self, DependencyError> {
        let bytes = orven_document::encode_value(value, orven_document::ValueLimits::default())
            .map_err(|_| DependencyError::Invalid)?;
        if bytes.len() > 1024 {
            return Err(DependencyError::Limit);
        }
        Ok(Self(bytes))
    }
    pub fn value(&self) -> Result<DocumentValue, DependencyError> {
        if self.0.len() > 1024 {
            return Err(DependencyError::Limit);
        }
        let value = orven_document::decode_value(&self.0, orven_document::ValueLimits::default())
            .map_err(|_| DependencyError::Encoding)?;
        if Self::new(&value)?.0 != self.0 {
            return Err(DependencyError::Encoding);
        }
        Ok(value)
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DependencyIndexBound {
    Unbounded,
    Included(DependencyIndexValue),
    Excluded(DependencyIndexValue),
}
impl DependencyIndexBound {
    fn from_bound(bound: std::ops::Bound<&DocumentValue>) -> Result<Self, DependencyError> {
        Ok(match bound {
            std::ops::Bound::Unbounded => Self::Unbounded,
            std::ops::Bound::Included(v) => Self::Included(DependencyIndexValue::new(v)?),
            std::ops::Bound::Excluded(v) => Self::Excluded(DependencyIndexValue::new(v)?),
        })
    }
    fn value(&self) -> Result<Option<DocumentValue>, DependencyError> {
        match self {
            Self::Unbounded => Ok(None),
            Self::Included(v) | Self::Excluded(v) => Ok(Some(v.value()?)),
        }
    }
    fn native<'a>(
        &self,
        value: Option<&'a DocumentValue>,
    ) -> Result<std::ops::Bound<Option<&'a DocumentValue>>, DependencyError> {
        Ok(match self {
            Self::Unbounded => std::ops::Bound::Unbounded,
            Self::Included(_) => {
                std::ops::Bound::Included(Some(value.ok_or(DependencyError::Invalid)?))
            }
            Self::Excluded(_) => {
                std::ops::Bound::Excluded(Some(value.ok_or(DependencyError::Invalid)?))
            }
        })
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DependencyIndexSelection {
    Range {
        prefix: Vec<Option<DependencyIndexValue>>,
        lower: DependencyIndexBound,
        upper: DependencyIndexBound,
    },
    Equality {
        values: Vec<Option<DependencyIndexValue>>,
    },
}
impl DependencyIndexSelection {
    pub fn range(
        prefix: &[Option<&DocumentValue>],
        lower: std::ops::Bound<&DocumentValue>,
        upper: std::ops::Bound<&DocumentValue>,
    ) -> Result<Self, DependencyError> {
        if prefix.len() > 7 {
            return Err(DependencyError::Limit);
        }
        Ok(Self::Range {
            prefix: prefix
                .iter()
                .map(|v| v.map(DependencyIndexValue::new).transpose())
                .collect::<Result<_, _>>()?,
            lower: DependencyIndexBound::from_bound(lower)?,
            upper: DependencyIndexBound::from_bound(upper)?,
        })
    }

    pub fn equality(values: &[Option<&DocumentValue>]) -> Result<Self, DependencyError> {
        if values.len() > 8 {
            return Err(DependencyError::Limit);
        }
        Ok(Self::Equality {
            values: values
                .iter()
                .map(|v| v.map(DependencyIndexValue::new).transpose())
                .collect::<Result<_, _>>()?,
        })
    }
    pub fn bounds(&self, index: &IndexDefinition) -> Result<IndexBounds, DependencyError> {
        match self {
            Self::Range {
                prefix,
                lower,
                upper,
            } => {
                if prefix.len() > 7 {
                    return Err(DependencyError::Limit);
                }
                let decoded = prefix
                    .iter()
                    .map(|v| v.as_ref().map(DependencyIndexValue::value).transpose())
                    .collect::<Result<Vec<_>, _>>()?;
                let refs: Vec<_> = decoded.iter().map(Option::as_ref).collect();
                let low = lower.value()?;
                let high = upper.value()?;
                let bounds = IndexBounds::range(
                    index,
                    &refs,
                    lower.native(low.as_ref())?,
                    upper.native(high.as_ref())?,
                )
                .map_err(|_| DependencyError::Invalid)?;
                bounds.key_range().map_err(|_| DependencyError::Invalid)?;
                Ok(bounds)
            }
            Self::Equality { values } => {
                if values.len() > 8 {
                    return Err(DependencyError::Limit);
                }
                let decoded = values
                    .iter()
                    .map(|v| v.as_ref().map(DependencyIndexValue::value).transpose())
                    .collect::<Result<Vec<_>, _>>()?;
                let refs: Vec<_> = decoded.iter().map(Option::as_ref).collect();
                IndexBounds::equality(index, &refs).map_err(|_| DependencyError::Invalid)
            }
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyIndexedSource {
    pub scope: DependencyScope,
    pub index: IndexDefinition,
    pub selection: DependencyIndexSelection,
}
impl DependencyIndexedSource {
    pub fn rebind(mut self, scope: DependencyScope) -> Result<Self, DependencyError> {
        self.validate()?;
        if !self.scope.same_database(&scope) {
            return Err(DependencyError::Scope);
        }
        self.scope = scope;
        self.validate()?;
        Ok(self)
    }
}
impl DependencyValue for DependencyIndexedSource {
    const FORMAT: &'static str = "ORVDEPINDEXSOURCE1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.scope.validate()?;
        self.index.encode().map_err(|_| DependencyError::Invalid)?;
        if self.index.sparse() {
            return Err(DependencyError::Invalid);
        }
        self.selection.bounds(&self.index)?;
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DependencyPredicateRequirement {
    Absent,
    Count { minimum: u64, maximum: u64 },
    Field { record: String },
}
impl DependencyPredicateRequirement {
    pub fn satisfied(&self, records: &std::collections::BTreeMap<String, [u8; 16]>) -> bool {
        match self {
            Self::Field { record } => records.contains_key(record),
            Self::Absent => records.is_empty(),
            Self::Count { minimum, maximum } => {
                (records.len() as u64) >= *minimum && (records.len() as u64) <= *maximum
            }
        }
    }
    pub fn validate(&self) -> Result<(), DependencyError> {
        match self {
            Self::Absent => {}
            Self::Count { minimum, maximum } => {
                if minimum > maximum || *maximum > 4096 {
                    return Err(DependencyError::Limit);
                }
            }
            Self::Field { record } => {
                record
                    .parse::<orven_core::RecordId>()
                    .map_err(|_| DependencyError::Invalid)?;
            }
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyPredicateDefinition {
    pub id: DependencyId,
    pub source: DependencyIndexedSource,
    pub target: DependencyRecord,
    pub requirement: DependencyPredicateRequirement,
    pub on_invalid: DependencyInvalidation,
}
impl DependencyPredicateDefinition {
    pub fn rebind(mut self, scope: DependencyScope) -> Result<Self, DependencyError> {
        self.validate()?;
        self.id = self.id.rebind(scope.clone())?;
        self.source = self.source.rebind(scope.clone())?;
        self.target = self.target.rebind(scope)?;
        self.validate()?;
        Ok(self)
    }
}
impl DependencyValue for DependencyPredicateDefinition {
    const FORMAT: &'static str = "ORVDEPPREDDEF1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.id.validate()?;
        self.source.validate()?;
        self.target.validate_scope(self.id.scope())?;
        self.requirement.validate()?;
        if &self.source.scope != self.id.scope() {
            return Err(DependencyError::Scope);
        }
        if let DependencyPredicateRequirement::Field { record } = &self.requirement
            && self
                .source
                .index
                .collection()
                .map_err(|_| DependencyError::Invalid)?
                .as_str()
                == self.target.collection()
            && record == self.target.record()
        {
            return Err(DependencyError::Cycle);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyPredicate {
    pub definition: DependencyPredicateDefinition,
    pub policy: DependencyPolicyVersion,
}
impl DependencyPredicate {
    pub fn new(
        definition: DependencyPredicateDefinition,
        revision: Revision,
    ) -> Result<Self, DependencyError> {
        let value = Self {
            definition,
            policy: DependencyPolicyVersion::new(1, revision)?,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn replacement(
        &self,
        definition: DependencyPredicateDefinition,
        revision: Revision,
    ) -> Result<Self, DependencyError> {
        self.validate()?;
        if definition.id != self.definition.id {
            return Err(DependencyError::Scope);
        }
        let value = Self {
            definition,
            policy: self.policy.next(revision)?,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn decode_in_scope(bytes: &[u8], scope: DependencyScope) -> Result<Self, DependencyError> {
        let mut value = Self::decode(bytes)?;
        value.definition = value.definition.rebind(scope)?;
        Ok(value)
    }
}
impl DependencyValue for DependencyPredicate {
    const FORMAT: &'static str = "ORVDEPPREDICATE1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.definition.validate()?;
        self.policy.validate()
    }
}
