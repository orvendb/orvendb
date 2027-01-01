use crate::{LifecycleError, LifecycleEvent, LifecycleValue, PolicyDefinition, RecordLifecycle};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleHistoryRecord {
    pub event: LifecycleEvent,
    pub before: Option<RecordLifecycle>,
    pub after: RecordLifecycle,
    pub policy: Option<PolicyDefinition>,
    pub previous_policy: Option<PolicyDefinition>,
}
impl LifecycleValue for LifecycleHistoryRecord {
    const FORMAT: &'static str = "ORVLCHISTORY1";
    fn validate(&self) -> Result<(), LifecycleError> {
        self.event.validate()?;
        self.after.validate()?;
        if let Some(before) = &self.before {
            before.validate()?;
        }
        if let Some(policy) = &self.policy {
            policy.validate()?;
        }
        if let Some(policy) = &self.previous_policy {
            policy.validate()?;
        }
        if self.event.lifecycle_revision != self.after.revision
            || self.event.document_revision != self.after.document
            || self.event.sequence != self.after.event_sequence
            || self.event.policy != self.after.policy
            || self.policy.as_ref().map(|p| &p.reference) != self.event.policy.as_ref()
            || self.previous_policy.as_ref().map(|p| &p.reference)
                != self.event.previous_policy.as_ref()
            || self.before.as_ref().map(|m| m.revision) != self.event.previous_lifecycle_revision
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
