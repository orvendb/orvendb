use crate::{LifecycleRequirement, LifecycleToken, Transaction, TransactionError};
use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, value::DocumentValue as V,
};
use orven_lifecycle::{
    EffectiveValidity, LifecycleAction, LifecycleError, LifecycleState, RecordLifecycle,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn renew_lifecycle(
        mut self,
        token: &LifecycleToken,
        until: Timestamp,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, RecordLifecycle), TransactionError> {
        let (view, policy) =
            self.checked_lifecycle(token, LifecycleAction::Renew, authorize, cancel)?;
        let policy = policy.ok_or(LifecycleError::Disallowed)?;
        if matches!(
            view.metadata.state,
            LifecycleState::Archived | LifecycleState::Deleted
        ) {
            return Err(LifecycleError::Disallowed.into());
        }
        let status = orven_lifecycle::evaluate_validity(
            &view.document,
            Some(&view.metadata),
            Some(&policy),
            self.clock(),
        )?;
        if (status == EffectiveValidity::Expired
            || view
                .metadata
                .effective_interval()
                .end()
                .is_some_and(|t| self.clock().effective_time() >= t))
            && !policy.rules.allow_expired_renewal
        {
            return Err(LifecycleError::Expired.into());
        }
        if !policy.rules.allow_expired_renewal {
            self.guard_deadline(view.metadata.effective_interval().end());
        }
        self.guard_deadline(Some(until));
        let now = self.clock().effective_time();
        let maximum = now
            .checked_add(std::time::Duration::from_micros(
                policy
                    .rules
                    .maximum_renewal_micros
                    .ok_or(LifecycleError::Disallowed)?,
            ))
            .map_err(|_| LifecycleError::Invalid)?;
        if until <= now {
            return Err(LifecycleError::Expired.into());
        }
        if until > maximum || view.metadata.interval.end().is_none_or(|old| until <= old) {
            return Err(LifecycleError::Disallowed.into());
        }
        let field = policy
            .rules
            .sources
            .until
            .as_ref()
            .ok_or(LifecycleError::Disallowed)?;
        let mut value = view
            .document
            .body()
            .ok_or(LifecycleError::Disallowed)?
            .value()
            .clone();
        let V::Object(fields) = &mut value else {
            return Err(LifecycleError::Invalid.into());
        };
        fields.insert(field.clone(), V::Timestamp(until));
        self.ensure_document_writable(&token.collection, cancel)?;
        let (body, schema) = self.prepare_document_body(
            &token.collection,
            value,
            orven_document::ValueLimits::default(),
            cancel,
        )?;
        if policy.interval(&body)?.end() != Some(until) {
            return Err(LifecycleError::Invalid.into());
        }
        let document = orven_document::StoredDocument::new(
            view.document.identity().clone(),
            crate::catalog::catalog_revision()?,
            schema,
            body,
        );
        self.stage_document_lifecycle(
            &document,
            orven_document::ValueLimits::default(),
            true,
            None,
            cancel,
        )?;
        let metadata = self
            .record_lifecycle(&token.collection, &token.record, cancel)?
            .ok_or(LifecycleError::Missing)?;
        Ok((self, metadata))
    }
}
