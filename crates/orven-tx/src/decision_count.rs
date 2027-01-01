use crate::decision_evidence::{evidence_access, evidence_return};
use crate::{DocumentSnapshot, TransactionError};
use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionEvidence, DecisionResource, IndexedDecisionEvidence,
};
use orven_dependency::DependencyIndexedSource;
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn capture_decision_count(
        &self,
        source: DependencyIndexedSource,
        bounds: (u16, u16),
        now: Timestamp,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        let resource = DecisionResource::Index {
            collection: source.index.collection()?.as_str().into(),
            name: source.index.name().into(),
        };
        let (actor, requirement) = evidence_access(authority, &source.scope, resource)?;
        let records = self.decision_index_records(&source, now, cancel)?;
        let evidence = IndexedDecisionEvidence {
            source,
            minimum: bounds.0,
            maximum: bounds.1,
            records,
        };
        evidence.validate(&crate::dependency_scope(self.branch())?)?;
        evidence_return(authority, &actor, &requirement)?;
        Ok(DecisionEvidence::Count(Box::new(evidence)))
    }
}

impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn capture_decision_range(
        &self,
        source: DependencyIndexedSource,
        now: Timestamp,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionEvidence, TransactionError> {
        if !matches!(
            source.selection,
            orven_dependency::DependencyIndexSelection::Range { .. }
        ) {
            return Err(orven_decision::DecisionError::Invalid.into());
        }
        let resource = DecisionResource::Index {
            collection: source.index.collection()?.as_str().into(),
            name: source.index.name().into(),
        };
        let (actor, requirement) = evidence_access(authority, &source.scope, resource)?;
        let records = self.decision_index_records(&source, now, cancel)?;
        let evidence = IndexedDecisionEvidence {
            source,
            minimum: 0,
            maximum: 256,
            records,
        };
        evidence.validate(&crate::dependency_scope(self.branch())?)?;
        evidence_return(authority, &actor, &requirement)?;
        Ok(DecisionEvidence::Range(Box::new(evidence)))
    }
}
