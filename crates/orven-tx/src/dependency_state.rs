use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    dependency_storage::{dependency_root, dependency_scope},
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyError, DependencyRecord, DependencyState};
pub(crate) fn state_key(record: &DependencyRecord) -> Vec<u8> {
    crate::lifecycle_storage::record_key(record.collection(), record.record().as_bytes())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_state(
        &mut self,
        record: &DependencyRecord,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyState>, TransactionError> {
        let scope = dependency_scope(self.identity().branch())?;
        record.validate_scope(&scope)?;
        let state = self
            .read_bytes(
                &dependency_root("states")?,
                &state_key(record),
                65536,
                cancel,
            )?
            .map(|b| DependencyState::decode_in_scope(&b, scope))
            .transpose()?;
        if state.as_ref().is_some_and(|s| &s.record != record) {
            return Err(DependencyError::Encoding.into());
        }
        Ok(state)
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_state(
        &self,
        record: &DependencyRecord,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyState>, TransactionError> {
        let scope = dependency_scope(self.branch())?;
        record.validate_scope(&scope)?;
        let state = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("states")?,
            &state_key(record),
            65536,
            cancel,
        )?
        .map(|b| DependencyState::decode_in_scope(&b, scope))
        .transpose()?;
        if state.as_ref().is_some_and(|s| &s.record != record) {
            return Err(DependencyError::Encoding.into());
        }
        Ok(state)
    }
}
