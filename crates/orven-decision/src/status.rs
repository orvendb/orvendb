use crate::DecisionError;
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DecisionStatus {
    Pending,
    Approved,
    Committed,
    Stale,
    Expired,
    Rejected,
    Cancelled,
}
impl DecisionStatus {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Committed | Self::Stale | Self::Expired | Self::Rejected | Self::Cancelled
        )
    }
    pub fn allows(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Pending,
                Self::Approved | Self::Cancelled | Self::Stale | Self::Expired | Self::Rejected
            ) | (
                Self::Approved,
                Self::Pending
                    | Self::Committed
                    | Self::Cancelled
                    | Self::Stale
                    | Self::Expired
                    | Self::Rejected
            )
        )
    }
    pub fn transition(self, next: Self) -> Result<Self, DecisionError> {
        if self.allows(next) {
            Ok(next)
        } else {
            Err(DecisionError::Conflict)
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionMutationOutcome {
    pub collection: String,
    pub record: String,
    pub revision: [u8; 16],
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionOutcome {
    pub transaction: String,
    pub request_revision: [u8; 16],
    pub promoted_at: i64,
    pub mutations: Vec<DecisionMutationOutcome>,
}
