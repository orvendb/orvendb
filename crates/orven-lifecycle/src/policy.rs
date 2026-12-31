use crate::{LifecycleError, LifecycleValue, PolicyReference, ValidityInterval};
use orven_core::value::{DocumentValue as V, FieldValue};
use orven_document::{DocumentBody, SchemaDefinition, ValueType};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LifecycleAction {
    Activate,
    Renew,
    Suspend,
    Reactivate,
    Archive,
    Delete,
    Override,
    Expire,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValiditySources {
    pub from: Option<String>,
    pub until: Option<String>,
    pub activation: Option<String>,
}
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecyclePolicy {
    pub sources: ValiditySources,
    pub actions: Vec<LifecycleAction>,
    pub maximum_renewal_micros: Option<u64>,
    pub allow_expired_renewal: bool,
    pub reactivation_references: Vec<String>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyDefinition {
    pub reference: PolicyReference,
    pub rules: LifecyclePolicy,
}
impl LifecyclePolicy {
    pub fn compatible_update_from(&self, old: &Self) -> bool {
        self.sources == old.sources
            && self.reactivation_references == old.reactivation_references
            && self.actions.iter().all(|a| old.actions.contains(a))
            && (!self.allow_expired_renewal || old.allow_expired_renewal)
            && match (self.maximum_renewal_micros, old.maximum_renewal_micros) {
                (Some(a), Some(b)) => a <= b,
                (None, _) => true,
                _ => false,
            }
    }
}
impl PolicyDefinition {
    pub fn validate_schema(&self, schema: &SchemaDefinition) -> Result<(), LifecycleError> {
        self.validate()?;
        let mut fields = Vec::new();
        for name in [&self.rules.sources.from, &self.rules.sources.until]
            .into_iter()
            .flatten()
        {
            fields.push((name, ValueType::Timestamp));
        }
        if let Some(name) = &self.rules.sources.activation {
            fields.push((name, ValueType::Boolean));
        }
        for name in &self.rules.reactivation_references {
            fields.push((name, ValueType::Reference));
        }
        for (name, kind) in fields {
            let field = schema.fields().get(name).ok_or(LifecycleError::Invalid)?;
            if field.kind != kind
                || !field.required
                || field.nullable
                || kind == ValueType::Timestamp && field.computed.is_some()
            {
                return Err(LifecycleError::Invalid);
            }
        }
        Ok(())
    }
    pub fn interval(&self, body: &DocumentBody) -> Result<ValidityInterval, LifecycleError> {
        let timestamp=|name:&Option<String>|->Result<Option<orven_core::clock::Timestamp>,LifecycleError>{match name{None=>Ok(None),Some(name)=>match body.field(name){FieldValue::Present(V::Timestamp(time))=>Ok(Some(*time)),_=>Err(LifecycleError::Invalid)}}};
        ValidityInterval::new(
            timestamp(&self.rules.sources.from)?,
            timestamp(&self.rules.sources.until)?,
        )
        .map_err(|_| LifecycleError::Invalid)
    }
    pub fn conditions_allow(&self, body: &DocumentBody) -> Result<bool, LifecycleError> {
        match &self.rules.sources.activation {
            None => Ok(true),
            Some(name) => match body.field(name) {
                FieldValue::Present(V::Boolean(value)) => Ok(*value),
                _ => Err(LifecycleError::Invalid),
            },
        }
    }
    pub fn permits(&self, action: LifecycleAction) -> bool {
        matches!(action, LifecycleAction::Expire | LifecycleAction::Activate)
            || self.rules.actions.contains(&action)
    }
}
impl LifecycleValue for PolicyDefinition {
    const FORMAT: &'static str = "ORVLCPOLICY1";
    fn validate(&self) -> Result<(), LifecycleError> {
        self.reference.validate()?;
        if self.rules.actions.len() > 8 || self.rules.reactivation_references.len() > 16 {
            return Err(LifecycleError::Limit);
        }
        for (i, action) in self.rules.actions.iter().enumerate() {
            if self.rules.actions.iter().skip(i + 1).any(|a| a == action) {
                return Err(LifecycleError::Invalid);
            }
        }
        for name in [
            &self.rules.sources.from,
            &self.rules.sources.until,
            &self.rules.sources.activation,
        ]
        .into_iter()
        .flatten()
        .chain(self.rules.reactivation_references.iter())
        {
            orven_document::check_field_name(name).map_err(|_| LifecycleError::Invalid)?;
        }
        for (i, name) in self.rules.reactivation_references.iter().enumerate() {
            if self
                .rules
                .reactivation_references
                .iter()
                .skip(i + 1)
                .any(|n| n == name)
            {
                return Err(LifecycleError::Invalid);
            }
        }
        if self.rules.actions.contains(&LifecycleAction::Renew)
            && (self.rules.sources.until.is_none()
                || self
                    .rules
                    .maximum_renewal_micros
                    .is_none_or(|n| n == 0 || n > i64::MAX as u64))
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
