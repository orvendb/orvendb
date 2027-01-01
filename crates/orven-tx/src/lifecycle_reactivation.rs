use crate::{
    LifecycleOperation, LifecycleRequirement, LifecycleToken, Transaction, TransactionError,
};
use orven_core::{
    RecordReference, Revision,
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use orven_lifecycle::{
    EffectiveValidity, LifecycleAction, LifecycleError, LifecycleState, RecordLifecycle,
};
#[derive(Clone)]
pub struct LifecycleDependencyEvidence {
    pub reference: RecordReference,
    pub revision: Revision,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn reactivate_lifecycle(
        mut self,
        token: &LifecycleToken,
        evidence: &[LifecycleDependencyEvidence],
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        if evidence.len() > 16 {
            return Err(LifecycleError::Limit.into());
        }
        let (view, policy) =
            self.checked_lifecycle(token, LifecycleAction::Reactivate, authorize, cancel)?;
        if view.metadata.state != LifecycleState::Suspended {
            return Err(LifecycleError::Disallowed.into());
        }
        let mut meta = view.metadata;
        meta.state = LifecycleState::Enabled;
        meta.reason = None;
        match orven_lifecycle::evaluate_validity(
            &view.document,
            Some(&meta),
            policy.as_ref(),
            self.clock(),
        )? {
            EffectiveValidity::Active => {}
            EffectiveValidity::Expired => return Err(LifecycleError::Expired.into()),
            _ => return Err(LifecycleError::ConditionFailed.into()),
        }
        let mut references = Vec::new();
        if let Some(policy) = &policy {
            for field in &policy.rules.reactivation_references {
                let FieldValue::Present(V::Reference(reference)) = view
                    .document
                    .body()
                    .ok_or(LifecycleError::Invalid)?
                    .field(field)
                else {
                    return Err(LifecycleError::DependenciesInvalid.into());
                };
                if !references.contains(reference.as_ref()) {
                    references.push(reference.as_ref().clone());
                }
            }
        }
        if evidence.len() != references.len() {
            return Err(LifecycleError::DependenciesInvalid.into());
        }
        for reference in references {
            cancel.check()?;
            if reference.store() != self.snapshot_root().store_id()
                || reference.database() != self.snapshot_root().database()
            {
                return Err(LifecycleError::Denied.into());
            }
            self.authorize_lifecycle(
                LifecycleOperation::ReadDependency,
                reference.collection(),
                Some(reference.record()),
                authorize,
            )?;
            let guard = evidence
                .iter()
                .find(|e| e.reference == reference)
                .ok_or(LifecycleError::DependenciesInvalid)?;
            let record = self
                .effective_document(reference.collection(), reference.record(), cancel)?
                .ok_or(LifecycleError::DependenciesInvalid)?;
            self.guard_dependency(reference.collection(), reference.record(), guard.revision)?;
            if record.revision() != guard.revision {
                return Err(LifecycleError::DependenciesInvalid.into());
            }
        }
        self.guard_deadline(meta.effective_interval().end());
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut meta, cancel)?;
        Ok((self, meta))
    }
}
