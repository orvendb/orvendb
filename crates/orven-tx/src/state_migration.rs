use crate::{StateAuthorizer, StateOperation, StateRequirement, Transaction, TransactionError};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_state::{RecordState, StateAudit, StateError, StateMigration, StateValue};
use std::sync::Arc;
pub(crate) struct StateMigrationChange {
    pub before: RecordState,
    pub after: RecordState,
    pub mapping: StateMigration,
    pub actor: String,
    pub authority: Arc<dyn StateAuthorizer>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    fn state_migration_requirement(&self, change: &StateMigrationChange) -> StateRequirement {
        StateRequirement {
            operation: StateOperation::MigrateState,
            branch: self.identity().branch().clone(),
            machine: change.before.binding.id.clone(),
            record: Some(change.before.record.clone()),
            target: Some(change.before.record.clone()),
            binding: Some(change.before.binding.clone()),
            destination: Some(change.after.binding.clone()),
            transition: None,
            document_revision: Some(Revision::from_bytes(change.before.document)),
            state_revision: Some(Revision::from_bytes(change.before.revision)),
            capability: None,
            dependency: None,
            indexed: None,
            validity: None,
        }
    }
    fn authorize_state_migration(
        &self,
        change: &StateMigrationChange,
    ) -> Result<(), TransactionError> {
        if change.authority.actor() != Some(change.actor.as_str()) {
            return Err(StateError::Denied.into());
        }
        let requirement = self.state_migration_requirement(change);
        if !change.authority.authorize(&requirement) {
            return Err(StateError::Denied.into());
        }
        Ok(())
    }
    pub fn migrate_states(
        mut self,
        mapping: &StateMigration,
        records: Vec<RecordState>,
        authority: Arc<dyn StateAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, Vec<RecordState>), TransactionError> {
        if matches!(self.clock(), orven_core::clock::ClockContext::Pinned(_)) {
            return Err(StateError::Denied.into());
        }
        mapping.validate()?;
        if records.is_empty() || records.len().saturating_add(self.state_migrations.len()) > 32 {
            return Err(StateError::Limit.into());
        }
        let source = self
            .state_machine_version(&mapping.from.id, mapping.from.policy.version(), cancel)?
            .ok_or(StateError::Missing)?;
        let destination = self
            .state_machine(&mapping.to.id.collection()?, cancel)?
            .ok_or(StateError::Missing)?;
        mapping.validate_versions(&source, &destination)?;
        let actor = authority.actor().ok_or(StateError::Denied)?.to_owned();
        let mut outcomes = Vec::new();
        for before in records {
            cancel.check()?;
            before
                .record
                .validate_scope(&crate::dependency_scope(self.identity().branch())?)?;
            let reference = before.record.reference()?;
            if before.binding != mapping.from
                || before.deleted
                || self
                    .record_state(reference.collection(), reference.record(), cancel)?
                    .as_ref()
                    != Some(&before)
                || self
                    .state_migrations
                    .iter()
                    .any(|m| m.before.record == before.record)
                || self
                    .state_transitions
                    .iter()
                    .any(|t| t.request.record == before.record)
            {
                return Err(StateError::Conflict.into());
            }
            if crate::DocumentSnapshot::new(self.reader, &self.pin)?
                .record_state(reference.collection(), reference.record(), cancel)?
                .is_none()
            {
                return Err(StateError::Conflict.into());
            }
            let mut after = before.clone();
            after.binding = mapping.to.clone();
            after.state = mapping
                .states
                .get(&before.state)
                .ok_or(StateError::Invalid)?
                .clone();
            after.revision = crate::catalog::catalog_revision()?.to_bytes();
            let mut change = StateMigrationChange {
                before,
                after,
                mapping: mapping.clone(),
                actor: actor.clone(),
                authority: authority.clone(),
            };
            self.authorize_state_migration(&change)?;
            let old = self
                .document(
                    reference.collection(),
                    reference.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .ok_or(StateError::Missing)?;
            let body = old.body().ok_or(StateError::Missing)?.clone();
            let bytes = body
                .footprint()
                .estimated_memory_bytes
                .saturating_add(16384);
            if self.tracked_bytes().saturating_add(bytes) > self.limits.maximum_bytes() {
                return Err(StateError::Limit.into());
            }
            self.read_bytes = self.read_bytes.saturating_add(bytes);
            let document = orven_document::StoredDocument::new(
                old.identity().clone(),
                crate::catalog::catalog_revision()?,
                old.schema(),
                body,
            );
            self.stage_document(&document, orven_document::ValueLimits::default(), cancel)?;
            change.after.document = document.revision().to_bytes();
            self.stage_internal(
                &crate::state_root("records")?,
                &crate::lifecycle_storage::record_key(
                    reference.collection().as_str(),
                    reference.record().as_str().as_bytes(),
                ),
                Some(&change.after.encode()?),
                cancel,
            )?;
            self.append_state_audit(
                &StateAudit {
                    simulated: matches!(
                        self.clock(),
                        orven_core::clock::ClockContext::Simulated(_)
                    ),
                    before: change.before.clone(),
                    after: change.after.clone(),
                    rule: None,
                    actor: actor.clone(),
                    transaction: self.identity().id().as_str().into(),
                    origin_branch: self.identity().branch().id().as_str().into(),
                    at_micros: self.clock().effective_time().unix_micros(),
                },
                cancel,
            )?;
            crate::state_diagnostics::StateCounters::increment(&self.state_counters.migrations, 1);
            outcomes.push(change.after.clone());
            self.guard_state_authority(crate::state_commit::StateCommitAuthority {
                counters: self.state_counters.clone(),
                authority: change.authority.clone(),
                actor: change.actor.clone(),
                requirements: vec![self.state_migration_requirement(&change)],
            })?;
            self.state_migrations.push(change);
        }
        Ok((self, outcomes))
    }
    pub(crate) fn validate_state_migrations(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let migrations = std::mem::take(&mut self.state_migrations);
        for change in &migrations {
            cancel.check()?;
            self.authorize_state_migration(change)?;
            let source = self
                .state_machine_version(
                    &change.mapping.from.id,
                    change.mapping.from.policy.version(),
                    cancel,
                )?
                .ok_or(StateError::Missing)?;
            let destination = self
                .state_machine(&change.mapping.to.id.collection()?, cancel)?
                .ok_or(StateError::Missing)?;
            change.mapping.validate_versions(&source, &destination)?;
            let reference = change.after.record.reference()?;
            if self
                .record_state(reference.collection(), reference.record(), cancel)?
                .as_ref()
                != Some(&change.after)
            {
                return Err(StateError::Conflict.into());
            }
        }
        self.state_migrations = migrations;
        Ok(())
    }
}
