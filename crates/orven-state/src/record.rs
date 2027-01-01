use crate::{StateError, StateMachineBinding, StateName, StateScope, StateValue};
use orven_dependency::{DependencyRecord, DependencyValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordState {
    pub record: DependencyRecord,
    pub binding: StateMachineBinding,
    pub state: StateName,
    pub document: [u8; 16],
    pub revision: [u8; 16],
    pub deleted: bool,
}
impl RecordState {
    pub fn decode_in_scope(bytes: &[u8], scope: StateScope) -> Result<Self, StateError> {
        let mut value = Self::decode(bytes)?;
        value.record = value
            .record
            .rebind(scope.clone())
            .map_err(|_| StateError::Scope)?;
        value.binding.id = value.binding.id.rebind(scope)?;
        value.validate()?;
        Ok(value)
    }
}
impl StateValue for RecordState {
    const FORMAT: &'static str = "ORVRECORDSTATE1";
    fn validate(&self) -> Result<(), StateError> {
        self.record.validate().map_err(|_| StateError::Scope)?;
        self.binding.validate()?;
        self.state.validate()?;
        if self.record.scope() != self.binding.id.scope()
            || self.record.collection() != self.binding.id.collection()?.as_str()
        {
            return Err(StateError::Scope);
        }
        if self.document == [0; 16] || self.revision == [0; 16] {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
