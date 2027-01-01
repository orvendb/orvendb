use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::DependencyRecord;
use orven_state::{StateAudit, StateError, StateValue};
pub(crate) fn audit_key(record: &DependencyRecord, revision: [u8; 16]) -> Vec<u8> {
    let mut key = crate::dependency_storage::index_prefix(record);
    key.extend_from_slice(&revision);
    key
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn append_state_audit(
        &mut self,
        audit: &StateAudit,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        audit.validate()?;
        let key = audit_key(&audit.after.record, audit.after.revision);
        if self
            .read_bytes(&crate::state_root("audit")?, &key, 65536, cancel)?
            .is_some()
        {
            return Err(StateError::Conflict.into());
        }
        self.persist_lifecycle_clock(cancel)?;
        self.stage_internal(
            &crate::state_root("audit")?,
            &key,
            Some(&audit.encode()?),
            cancel,
        )?;
        self.append_state_event(audit, cancel)
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn state_audit(
        &self,
        record: &DependencyRecord,
        revision: [u8; 16],
        cancel: &CancellationToken,
    ) -> Result<Option<StateAudit>, TransactionError> {
        let scope = crate::dependency_scope(self.branch())?;
        record.validate_scope(&scope)?;
        let bytes = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &crate::state_root("audit")?,
            &audit_key(record, revision),
            65536,
            cancel,
        )?;
        let audit = bytes
            .map(|b| StateAudit::decode_in_scope(&b, scope))
            .transpose()?;
        if audit
            .as_ref()
            .is_some_and(|a| a.after.record != *record || a.after.revision != revision)
        {
            return Err(StateError::Encoding.into());
        }
        Ok(audit)
    }
}
