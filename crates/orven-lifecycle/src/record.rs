use crate::{LifecycleError, LifecycleValue, ValidityInterval};
use orven_core::Revision;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LifecycleState {
    Pending,
    Enabled,
    Expired,
    Suspended,
    Archived,
    Deleted,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordLifecycle {
    #[serde(default)]
    pub event_sequence: u64,
    #[serde(default)]
    pub override_interval: Option<ValidityInterval>,
    #[serde(default)]
    pub policy: Option<crate::PolicyReference>,
    pub document: [u8; 16],
    pub revision: [u8; 16],
    pub interval: ValidityInterval,
    pub state: LifecycleState,
    pub reason: Option<String>,
}
impl RecordLifecycle {
    pub fn effective_interval(&self) -> ValidityInterval {
        self.override_interval.unwrap_or(self.interval)
    }
    pub fn new(document: Revision, revision: Revision, interval: ValidityInterval) -> Self {
        Self {
            event_sequence: 0,
            policy: None,
            override_interval: None,
            document: document.to_bytes(),
            revision: revision.to_bytes(),
            interval,
            state: LifecycleState::Enabled,
            reason: None,
        }
    }
    pub fn document_revision(&self) -> Revision {
        Revision::from_bytes(self.document)
    }
    pub fn revision(&self) -> Revision {
        Revision::from_bytes(self.revision)
    }
}
impl LifecycleValue for RecordLifecycle {
    const FORMAT: &'static str = "ORVLCRECORD1";
    fn validate(&self) -> Result<(), LifecycleError> {
        if self
            .override_interval
            .is_some_and(|v| !v.is_subset_of(self.interval))
        {
            return Err(LifecycleError::Disallowed);
        }
        if let Some(policy) = &self.policy {
            policy.validate()?;
        }
        if matches!(
            self.state,
            LifecycleState::Suspended | LifecycleState::Archived
        ) && self.reason.is_none()
        {
            return Err(LifecycleError::Invalid);
        }
        if self.document == [0; 16]
            || self.revision == [0; 16]
            || self
                .reason
                .as_ref()
                .is_some_and(|r| r.is_empty() || r.len() > 512 || r.chars().any(char::is_control))
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
