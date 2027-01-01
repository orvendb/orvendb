use crate::{DecisionId, DecisionOutcome, DecisionRecord, DecisionStatus};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecisionSummary {
    pub id: DecisionId,
    pub revision: [u8; 16],
    pub request_revision: [u8; 16],
    pub status: DecisionStatus,
    pub proposer: String,
    pub created_at: i64,
    pub deadline: i64,
    pub candidate_revision: Option<[u8; 16]>,
    pub retired: bool,
    pub outcome: Option<DecisionOutcome>,
}
impl DecisionRecord {
    pub fn summary(&self) -> DecisionSummary {
        DecisionSummary {
            id: self.id.clone(),
            revision: self.revision,
            request_revision: self.request_revision,
            status: self.status,
            proposer: self.proposer.clone(),
            created_at: self.created_at,
            deadline: self.request.deadline,
            candidate_revision: self.request.source.as_ref().map(|s| s.snapshot.revision),
            retired: self.retired,
            outcome: self.outcome.clone(),
        }
    }
}
