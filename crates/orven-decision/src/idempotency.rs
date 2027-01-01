use crate::{DecisionError, DecisionRecord, DecisionRequest, DecisionScope};
pub const MAXIMUM_REQUEST_BYTES: usize = 524288;
pub fn check_actor(actor: &str) -> Result<(), DecisionError> {
    if actor.is_empty() || actor.len() > 128 || actor.chars().any(char::is_control) {
        return Err(DecisionError::Denied);
    }
    Ok(())
}
pub fn decision_idempotency_key(
    scope: &DecisionScope,
    actor: &str,
    key: &str,
) -> Result<Vec<u8>, DecisionError> {
    check_actor(actor)?;
    if key.is_empty() || key.len() > 64 || key.chars().any(char::is_control) {
        return Err(DecisionError::Invalid);
    }
    let mut bytes = crate::DecisionId::storage_prefix(scope)?;
    bytes.extend_from_slice(actor.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(key.as_bytes());
    Ok(bytes)
}
impl DecisionRequest {
    pub fn fingerprint(&self, scope: &DecisionScope) -> Result<Vec<u8>, DecisionError> {
        self.validate(scope)?;
        let bytes = serde_json::to_vec(self).map_err(|_| DecisionError::Encoding)?;
        if bytes.len() > MAXIMUM_REQUEST_BYTES {
            return Err(DecisionError::Limit);
        }
        Ok(bytes)
    }
}
impl DecisionRecord {
    pub fn check_idempotent_request(
        &self,
        actor: &str,
        request: &DecisionRequest,
    ) -> Result<(), DecisionError> {
        check_actor(actor)?;
        if self.proposer != actor
            || self.request.fingerprint(self.id.scope())? != request.fingerprint(self.id.scope())?
        {
            return Err(DecisionError::Conflict);
        }
        Ok(())
    }
}
