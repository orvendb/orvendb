use crate::decision_evidence::{evidence_access, evidence_return};
use crate::{DocumentSnapshot, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionEvidence, DecisionPolicyEvidence, DecisionResource,
    decision_policy_root,
};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn capture_decision_policy(
        &self,
        root: &str,
        key: &[u8],
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        decision_policy_root(root)?;
        let scope = crate::dependency_scope(self.branch())?;
        let (actor, requirement) = evidence_access(
            authority,
            &scope,
            DecisionResource::Policy {
                root: root.into(),
                key: key.to_vec(),
            },
        )?;
        let selected = orven_catalog::RootKey::new(orven_catalog::RootKind::Internal, root)?;
        let expected = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &selected,
            key,
            65536,
            cancel,
        )?;
        let evidence = DecisionPolicyEvidence {
            scope,
            root: root.into(),
            key: key.to_vec(),
            expected,
        };
        evidence.validate(&crate::dependency_scope(self.branch())?)?;
        evidence_return(authority, &actor, &requirement)?;
        Ok(DecisionEvidence::Policy(Box::new(evidence)))
    }
}
