use crate::{DecisionId, DecisionScope};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionOperation {
    Create,
    Read,
    List,
    Cancel,
    Promote,
    Approve,
    Revoke,
    RequireCapability,
    ReadEvidence,
    ApplyMutation,
    ResolveConflict,
    ApplyRule,
    Invalidate,
    Retire,
    Reevaluate,
    DispatchOutbox,
    AcknowledgeOutbox,
    ReadAudit,
    ReadEvents,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DecisionResource {
    Record { collection: String, record: String },
    Index { collection: String, name: String },
    Policy { root: String, key: Vec<u8> },
    Action { ordinal: usize },
    Outbox { ordinal: u16 },
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionRequirement {
    pub operation: DecisionOperation,
    pub scope: DecisionScope,
    pub decision: Option<DecisionId>,
    pub resource: Option<DecisionResource>,
    pub capability: Option<String>,
}
pub trait DecisionAuthorizer: Send + Sync {
    fn actor(&self) -> Option<&str>;
    fn authorize(&self, actor: &str, requirement: &DecisionRequirement) -> bool;
}
