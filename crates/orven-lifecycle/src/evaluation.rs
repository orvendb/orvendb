use crate::{LifecycleError, LifecycleState, LifecycleValue, PolicyDefinition, RecordLifecycle};
use orven_core::clock::ClockContext;
use orven_document::StoredDocument;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EffectiveValidity {
    Unmanaged,
    Active,
    NotYetActive,
    Expired,
    ConditionBlocked,
    Suspended,
    Archived,
    Deleted,
}
impl EffectiveValidity {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Unmanaged | Self::Active)
    }
}
pub fn evaluate_validity(
    document: &StoredDocument,
    metadata: Option<&RecordLifecycle>,
    policy: Option<&PolicyDefinition>,
    clock: ClockContext,
) -> Result<EffectiveValidity, LifecycleError> {
    let Some(metadata) = metadata else {
        if document.is_deleted() {
            return Ok(EffectiveValidity::Deleted);
        }
        if policy.is_some() {
            return Err(LifecycleError::Missing);
        }
        return Ok(EffectiveValidity::Unmanaged);
    };
    metadata.validate()?;
    if metadata.document_revision() != document.revision() {
        return Err(LifecycleError::Conflict);
    }
    if metadata.policy.as_ref() != policy.map(|p| &p.reference) {
        return Err(LifecycleError::PolicyChanged);
    }
    if document.is_deleted() || metadata.state == LifecycleState::Deleted {
        return Ok(EffectiveValidity::Deleted);
    }
    let body = document.body().ok_or(LifecycleError::Invalid)?;
    if let Some(policy) = policy {
        policy.validate()?;
        if policy.interval(body)? != metadata.interval {
            return Err(LifecycleError::Conflict);
        }
    }
    match metadata.state {
        LifecycleState::Archived => return Ok(EffectiveValidity::Archived),
        LifecycleState::Suspended => return Ok(EffectiveValidity::Suspended),
        LifecycleState::Expired => return Ok(EffectiveValidity::Expired),
        _ => {}
    }
    let interval = metadata.effective_interval();
    let now = clock.effective_time();
    if interval.start().is_some_and(|from| now < from) {
        return Ok(EffectiveValidity::NotYetActive);
    }
    if interval.end().is_some_and(|until| now >= until) {
        return Ok(EffectiveValidity::Expired);
    }
    if let Some(policy) = policy
        && !policy.conditions_allow(body)?
    {
        return Ok(EffectiveValidity::ConditionBlocked);
    }
    Ok(EffectiveValidity::Active)
}
