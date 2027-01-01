use crate::{LifecycleError, LifecycleValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkKind {
    Activate,
    Expire,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkState {
    Pending,
    Leased,
    Processed,
    Failed,
    Superseded,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LifecycleWork {
    pub branch: String,
    pub collection: String,
    pub record: String,
    pub kind: WorkKind,
    pub due_micros: i64,
    pub lifecycle_revision: [u8; 16],
    pub state: WorkState,
    pub attempts: u32,
    pub lease_owner: Option<String>,
    pub lease_until: Option<i64>,
    pub lease_revision: [u8; 16],
    pub failure: Option<String>,
}
impl LifecycleValue for LifecycleWork {
    const FORMAT: &'static str = "ORVLCWORK1";
    fn validate(&self) -> Result<(), LifecycleError> {
        self.collection
            .parse::<orven_core::CollectionId>()
            .map_err(|_| LifecycleError::Invalid)?;
        self.record
            .parse::<orven_core::RecordId>()
            .map_err(|_| LifecycleError::Invalid)?;
        self.branch
            .parse::<orven_core::identifier::BranchId>()
            .map_err(|_| LifecycleError::Invalid)?;
        if (self.state == WorkState::Failed) != self.failure.is_some()
            || self.lifecycle_revision == [0; 16]
            || self.lease_revision == [0; 16]
            || (self.state == WorkState::Leased)
                != (self.lease_owner.is_some() && self.lease_until.is_some())
            || (self.state != WorkState::Leased
                && (self.lease_owner.is_some() || self.lease_until.is_some()))
            || self.lease_owner.as_ref().is_some_and(|s| {
                s.is_empty()
                    || s.len() > 128
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
            || self.failure.as_ref().is_some_and(|s| {
                s.len() > 64 || !s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            })
        {
            return Err(LifecycleError::Invalid);
        }
        Ok(())
    }
}
