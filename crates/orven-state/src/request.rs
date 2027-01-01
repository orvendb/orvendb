use crate::{RecordState, StateError, StateTransitionId, StateValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateRequestReceipt {
    pub transition: StateTransitionId,
    pub expected_document: [u8; 16],
    pub expected_state: [u8; 16],
    pub actor: String,
    pub outcome: RecordState,
}
impl StateValue for StateRequestReceipt {
    const FORMAT: &'static str = "ORVSTATEREQUEST1";
    fn validate(&self) -> Result<(), StateError> {
        self.transition.validate()?;
        self.outcome.validate()?;
        if self.transition.machine != self.outcome.binding.id
            || self.transition.to != self.outcome.state
            || self.expected_document == [0; 16]
            || self.expected_state == [0; 16]
            || self.actor.is_empty()
            || self.actor.len() > 128
            || self.actor.chars().any(char::is_control)
        {
            return Err(StateError::Invalid);
        }
        Ok(())
    }
}
