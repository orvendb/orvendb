use crate::{LifecycleRequirement, LifecycleToken, Transaction, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{LifecycleAction, LifecycleError, LifecycleState, RecordLifecycle};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn delete_lifecycle(
        mut self,
        token: &LifecycleToken,
        reason: &str,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
            return Err(LifecycleError::Invalid.into());
        }
        let (view, _) =
            self.checked_lifecycle(token, LifecycleAction::Delete, authorize, cancel)?;
        self.ensure_document_writable(&token.collection, cancel)?;
        let tombstone = view
            .document
            .tombstone(crate::catalog::catalog_revision()?)?;
        self.stage_document_lifecycle(
            &tombstone,
            orven_document::ValueLimits::default(),
            false,
            Some(reason),
            cancel,
        )?;
        let meta = self
            .record_lifecycle(&token.collection, &token.record, cancel)?
            .ok_or(LifecycleError::Missing)?;
        Ok((self, meta))
    }
    pub fn archive_lifecycle(
        mut self,
        token: &LifecycleToken,
        reason: &str,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
            return Err(LifecycleError::Invalid.into());
        }
        let (view, _) =
            self.checked_lifecycle(token, LifecycleAction::Archive, authorize, cancel)?;
        if matches!(
            view.metadata.state,
            LifecycleState::Archived | LifecycleState::Deleted
        ) {
            return Err(LifecycleError::Disallowed.into());
        }
        let mut meta = view.metadata;
        meta.state = LifecycleState::Archived;
        meta.reason = Some(reason.into());
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut meta, cancel)?;
        Ok((self, meta))
    }
    pub fn suspend_lifecycle(
        mut self,
        token: &LifecycleToken,
        reason: &str,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
            return Err(LifecycleError::Invalid.into());
        }
        let (view, _) =
            self.checked_lifecycle(token, LifecycleAction::Suspend, authorize, cancel)?;
        if matches!(
            view.metadata.state,
            LifecycleState::Suspended | LifecycleState::Archived | LifecycleState::Deleted
        ) {
            return Err(LifecycleError::Disallowed.into());
        }
        let mut meta = view.metadata;
        meta.state = LifecycleState::Suspended;
        meta.reason = Some(reason.into());
        meta.revision = crate::catalog::catalog_revision()?.to_bytes();
        self.save_lifecycle(&token.collection, &token.record, &mut meta, cancel)?;
        Ok((self, meta))
    }
}
