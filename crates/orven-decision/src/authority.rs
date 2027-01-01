use crate::{DecisionId, DecisionScope};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionOperation {
    Reject,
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
    Collection {
        collection: String,
    },
    Approval {
        revision: [u8; 16],
        actor: String,
    },
    Proposal {
        request: Box<crate::DecisionRequest>,
    },
    Record {
        collection: String,
        record: String,
    },
    Index {
        collection: String,
        name: String,
    },
    Policy {
        root: String,
        key: Vec<u8>,
    },
    Action {
        ordinal: usize,
    },
    Outbox {
        ordinal: u16,
    },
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

impl DecisionRequirement {
    pub fn memory_bytes(&self) -> Result<usize, crate::DecisionError> {
        let payload = match &self.resource {
            Some(DecisionResource::Proposal { request }) => {
                request.fingerprint(&self.scope)?.len().saturating_mul(3)
            }
            Some(DecisionResource::Policy { key, .. }) => key.len().saturating_add(1024),
            _ => 1024,
        };
        Ok(payload.saturating_add(1024))
    }
}
