use crate::decision_authority::{DecisionCommitCheck, current_actor};
use crate::decision_storage::{
    decision_root, decision_scope, decision_snapshot, destination_roots, ensure_production,
    snapshot_reference,
};
use crate::{CommitReceipt, Transaction, TransactionError};
use orven_branch::{BranchCatalog, RootRegistry};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRecord,
    DecisionRequest, DecisionRequirement, DecisionStatus, decision_idempotency_key,
    fresh_decision_revision,
};
use std::sync::Arc;
pub enum DecisionCreation {
    Staged(PendingDecision),
    Existing(Box<DecisionRecord>),
}
pub struct PendingDecision {
    id: DecisionId,
    revision: [u8; 16],
    transaction: orven_core::identifier::TransactionId,
}
impl PendingDecision {
    pub(crate) fn new<R: PageReader + ?Sized>(
        tx: &Transaction<'_, '_, R>,
        record: &DecisionRecord,
    ) -> Self {
        Self {
            id: record.id.clone(),
            revision: record.revision,
            transaction: tx.identity().id().clone(),
        }
    }
    pub fn id(&self) -> &DecisionId {
        &self.id
    }
    pub fn revision(&self) -> [u8; 16] {
        self.revision
    }
    pub fn committed(&self, receipt: &CommitReceipt) -> Result<DecisionRecord, TransactionError> {
        if receipt.identity().id() != &self.transaction {
            return Err(DecisionError::Scope.into());
        }
        decision_scope(&self.id, receipt.identity().branch())?;
        let key = self.id.storage_key()?;
        let root = decision_root("records")?;
        let bytes = receipt
            .changes()
            .ok_or(DecisionError::Missing)?
            .entries()
            .iter()
            .find(|e| e.root_key() == &root && e.key() == key)
            .and_then(|e| e.after())
            .ok_or(DecisionError::Missing)?;
        let record = DecisionRecord::decode(bytes)?;
        if record.id != self.id || record.revision != self.revision {
            return Err(DecisionError::Conflict.into());
        }
        Ok(record)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn create_decision(
        mut self,
        registry: &RootRegistry,
        request: DecisionRequest,
        authority: Arc<dyn DecisionAuthorizer>,
        cancel: &CancellationToken,
    ) -> Result<(Self, DecisionCreation), TransactionError> {
        cancel.check()?;
        ensure_production(&self, registry)?;
        let scope = crate::dependency_scope(self.identity().branch())?;
        request.fingerprint(&scope)?;
        let actor = current_actor(authority.as_ref())?;
        let requirement = DecisionRequirement {
            operation: DecisionOperation::Create,
            scope: scope.clone(),
            decision: None,
            resource: Some(orven_decision::DecisionResource::Proposal {
                request: Box::new(request.clone()),
            }),
            capability: None,
        };
        if !authority.authorize(&actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        let key = decision_idempotency_key(&scope, &actor, &request.idempotency_key)?;
        if let Some(bytes) = self.read_bytes(&decision_root("idempotency")?, &key, 128, cancel)? {
            let name = std::str::from_utf8(&bytes).map_err(|_| DecisionError::Encoding)?;
            let id = DecisionId::new(scope, name)?;
            let read = DecisionRequirement {
                operation: DecisionOperation::Read,
                scope: id.scope().clone(),
                decision: Some(id.clone()),
                resource: None,
                capability: None,
            };
            if !authority.authorize(&actor, &read) {
                return Err(DecisionError::Denied.into());
            }
            let existing = self
                .read_decision_record(&id, cancel)?
                .ok_or(DecisionError::Encoding)?;
            existing.check_idempotent_request(&actor, &request)?;
            let record_key = id.storage_key()?;
            let staged = self
                .writes
                .iter()
                .any(|w| w.root_key().name() == "dc_records" && w.key() == record_key);
            if authority.actor() != Some(actor.as_str()) {
                return Err(DecisionError::Denied.into());
            }
            let result = if staged {
                DecisionCreation::Staged(PendingDecision::new(&self, &existing))
            } else {
                DecisionCreation::Existing(Box::new(existing))
            };
            return Ok((self, result));
        }
        if self.writes.iter().any(|w| {
            w.root_key().kind() != orven_catalog::RootKind::Internal
                || !w.root_key().name().starts_with("dc_")
        }) {
            return Err(DecisionError::Conflict.into());
        }
        let now = self.decision_now()?.unix_micros();
        if request.deadline <= now {
            return Err(DecisionError::Expired.into());
        }
        let mut pins = Vec::new();
        let mut heads = Vec::new();
        let base = if let Some(source) = &request.source {
            let reference = snapshot_reference(&source.snapshot)?;
            let pin = registry.pin_snapshot(&reference, cancel)?;
            let catalog_pin = registry.pin_catalog(cancel)?;
            let catalog = BranchCatalog::open(self.reader, catalog_pin.root(), cancel)?;
            let snapshot = catalog
                .read_snapshot(&reference, cancel)?
                .ok_or(DecisionError::Missing)?;
            if crate::dependency_scope(snapshot.source_branch())? != source.snapshot.scope
                || snapshot.root() != pin.root()
            {
                return Err(DecisionError::Scope.into());
            }
            let live = registry.pin_reader(snapshot.source_branch(), cancel)?;
            let head = registry.head_version(snapshot.source_branch(), cancel)?;
            if live.root() != pin.root() {
                return Err(DecisionError::Stale.into());
            }
            if head.head().revision() != reference.revision || head.head().root() != pin.root() {
                return Err(DecisionError::Stale.into());
            }
            let ancestor = catalog
                .common_ancestor(
                    snapshot.source_branch(),
                    self.identity().branch(),
                    4096,
                    cancel,
                )?
                .ok_or(DecisionError::Stale)?;
            pins.push(registry.pin_snapshot(ancestor.reference(), cancel)?);
            pins.push(pin);
            heads.push(head);
            Some(decision_snapshot(&ancestor)?)
        } else {
            None
        };
        let initial_status = if request.approvals.requirements.is_empty() {
            DecisionStatus::Approved
        } else {
            DecisionStatus::Pending
        };
        let record = DecisionRecord {
            stale_reason: None,
            note: None,
            approvals: Vec::new(),
            format: 1,
            id: DecisionId::generate(scope)?,
            revision: fresh_decision_revision()?,
            request_revision: fresh_decision_revision()?,
            proposer: actor.clone(),
            created_at: now,
            request,
            destination_roots: destination_roots(self.roots())?,
            base,
            retired: false,
            status: initial_status,
            outcome: None,
        };
        self.stage_decision_pins(&record, true)?;
        let pending = self.save_decision_record(&record, cancel)?;
        self.stage_internal(
            &decision_root("idempotency")?,
            &key,
            Some(record.id.name().as_bytes()),
            cancel,
        )?;
        let mut check = DecisionCommitCheck {
            clock: self.lifecycle_commit.source.clone(),
            tracker: self.lifecycle_commit.tracker.clone(),
            floor: self.clock().effective_time(),
            deadline: None,
            registry: registry.clone(),
            authority,
            actor: actor.clone(),
            requirements: vec![(actor, requirement)],
            pins,
            heads,
        };
        for evidence in &record.request.evidence {
            for resource in evidence.required_reads()? {
                let requirement = DecisionRequirement {
                    operation: DecisionOperation::ReadEvidence,
                    scope: evidence.scope().clone(),
                    decision: Some(record.id.clone()),
                    resource: Some(resource),
                    capability: None,
                };
                if !check.authority.authorize(&check.actor, &requirement) {
                    return Err(DecisionError::Denied.into());
                }
                check.requirements.push((check.actor.clone(), requirement));
            }
        }
        if let Some(source) = &record.request.source {
            for scope in [
                &source.snapshot.scope,
                &record.base.as_ref().ok_or(DecisionError::Encoding)?.scope,
            ] {
                for collection in &source.collections {
                    let requirement = DecisionRequirement {
                        operation: DecisionOperation::ReadEvidence,
                        scope: scope.clone(),
                        decision: Some(record.id.clone()),
                        resource: Some(orven_decision::DecisionResource::Collection {
                            collection: collection.clone(),
                        }),
                        capability: None,
                    };
                    if !check.authority.authorize(&check.actor, &requirement) {
                        return Err(DecisionError::Denied.into());
                    }
                    check.requirements.push((check.actor.clone(), requirement));
                }
            }
        }
        self.decision_deadline(&mut check, record.request.deadline)?;
        self.guard_decision_check(check)?;
        Ok((self, DecisionCreation::Staged(pending)))
    }
}
