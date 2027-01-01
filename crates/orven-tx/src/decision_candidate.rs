use crate::decision_storage::snapshot_reference;
use crate::{DocumentSnapshot, TransactionError};
use orven_branch::{RootPin, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRequirement,
    DecisionResource,
};
pub struct SealedDecisionCandidate {
    pub(crate) id: DecisionId,
    pub(crate) request_revision: [u8; 16],
    pub(crate) source: RootPin,
    pub(crate) base: RootPin,
}
impl SealedDecisionCandidate {
    pub fn id(&self) -> &DecisionId {
        &self.id
    }
    pub fn request_revision(&self) -> [u8; 16] {
        self.request_revision
    }
    pub fn source(&self) -> &RootPin {
        &self.source
    }
    pub fn base(&self) -> &RootPin {
        &self.base
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn pin_decision_candidate(
        &self,
        registry: &RootRegistry,
        id: &DecisionId,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<SealedDecisionCandidate, TransactionError> {
        if !registry.owns_pin(self.pin) {
            return Err(DecisionError::Scope.into());
        }
        let record = self
            .decision(id, authority, cancel)?
            .ok_or(DecisionError::Missing)?;
        if record.retired {
            return Err(DecisionError::Conflict.into());
        }
        let source = record
            .request
            .source
            .as_ref()
            .ok_or(DecisionError::Unsupported)?;
        let base = record.base.as_ref().ok_or(DecisionError::Encoding)?;
        let actor = crate::decision_authority::current_actor(authority)?;
        let mut checks = Vec::new();
        for scope in [&source.snapshot.scope, &base.scope] {
            for collection in &source.collections {
                let requirement = DecisionRequirement {
                    operation: DecisionOperation::ReadEvidence,
                    scope: scope.clone(),
                    decision: Some(id.clone()),
                    resource: Some(DecisionResource::Collection {
                        collection: collection.clone(),
                    }),
                    capability: None,
                };
                if !authority.authorize(&actor, &requirement) {
                    return Err(DecisionError::Denied.into());
                }
                checks.push(requirement);
            }
        }
        let selected = registry.pin_snapshot(&snapshot_reference(&source.snapshot)?, cancel)?;
        let base_pin = registry.pin_snapshot(&snapshot_reference(base)?, cancel)?;
        if crate::dependency_scope(selected.reference().branch().ok_or(DecisionError::Scope)?)?
            != source.snapshot.scope
            || crate::dependency_scope(base_pin.reference().branch().ok_or(DecisionError::Scope)?)?
                != base.scope
        {
            return Err(DecisionError::Scope.into());
        }
        if authority.actor() != Some(actor.as_str())
            || checks.iter().any(|r| !authority.authorize(&actor, r))
        {
            return Err(DecisionError::Denied.into());
        }
        Ok(SealedDecisionCandidate {
            id: id.clone(),
            request_revision: record.request_revision,
            source: selected,
            base: base_pin,
        })
    }
}
