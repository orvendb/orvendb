use crate::{ClockMode, LifecycleError, LifecycleState, LifecycleValue, PolicyReference};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum LifecycleCause {
    ValidityAssigned,
    PolicyBound,
    Activated,
    Expired,
    Renewed,
    Suspended,
    Reactivated,
    Archived,
    Deleted,
    OverrideChanged,
    PolicyUpgraded,
    DocumentChanged,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleEvent {
    #[serde(default)]
    pub history_recorded: bool,
    pub transaction: String,
    pub branch: String,
    pub collection: String,
    pub record: String,
    pub sequence: u64,
    pub at_micros: i64,
    pub clock_mode: ClockMode,
    pub from_state: Option<LifecycleState>,
    pub to_state: LifecycleState,
    pub cause: LifecycleCause,
    pub policy: Option<PolicyReference>,
    pub previous_policy: Option<PolicyReference>,
    pub document_revision: [u8; 16],
    pub lifecycle_revision: [u8; 16],
    pub previous_lifecycle_revision: Option<[u8; 16]>,
    pub reason: Option<String>,
}
impl LifecycleValue for LifecycleEvent {
    const FORMAT: &'static str = "ORVLCEVENT1";
    fn validate(&self) -> Result<(), LifecycleError> {
        self.transaction
            .parse::<orven_core::identifier::TransactionId>()
            .map_err(|_| LifecycleError::Invalid)?;
        self.branch
            .parse::<orven_core::identifier::BranchId>()
            .map_err(|_| LifecycleError::Invalid)?;
        self.collection
            .parse::<orven_core::CollectionId>()
            .map_err(|_| LifecycleError::Invalid)?;
        self.record
            .parse::<orven_core::RecordId>()
            .map_err(|_| LifecycleError::Invalid)?;
        if self.sequence == 0
            || self.document_revision == [0; 16]
            || self.lifecycle_revision == [0; 16]
            || self
                .reason
                .as_ref()
                .is_some_and(|r| r.is_empty() || r.len() > 512 || r.chars().any(char::is_control))
        {
            return Err(LifecycleError::Invalid);
        }
        if let Some(p) = &self.policy {
            p.validate()?;
        }
        if let Some(p) = &self.previous_policy {
            p.validate()?;
        }
        Ok(())
    }
}
