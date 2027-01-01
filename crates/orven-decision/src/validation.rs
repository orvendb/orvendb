use crate::DecisionStatus;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DecisionStaleness {
    Destination,
    Evidence { ordinal: u16 },
    Approval { revision: [u8; 16] },
    Proposer,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DecisionReadiness {
    Ready,
    AlreadyCommitted,
    AwaitingApprovals,
    Terminal(DecisionStatus),
    Expired,
    Stale(DecisionStaleness),
}
