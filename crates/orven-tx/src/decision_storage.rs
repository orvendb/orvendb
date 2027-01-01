use crate::{Transaction, TransactionError};
use orven_branch::{BranchIdentity, CatalogSnapshot, RootRegistry};
use orven_catalog::{CatalogRoots, RootKey, RootKind};
use orven_core::{
    cancellation::CancellationToken,
    page::PageReader,
    scope::{DatabaseScope, SnapshotReference},
};
use orven_decision::{
    DecisionError, DecisionId, DecisionRecord, DecisionRootBinding, DecisionSnapshot,
    MAXIMUM_DECISION_BYTES,
};
pub fn decision_root(name: &str) -> Result<RootKey, orven_catalog::CatalogError> {
    RootKey::new(RootKind::Internal, &format!("dc_{name}"))
}
pub(crate) fn decision_scope(
    id: &DecisionId,
    branch: &BranchIdentity,
) -> Result<(), TransactionError> {
    id.validate()?;
    if id.scope() != &crate::dependency_scope(branch)? {
        return Err(DecisionError::Scope.into());
    }
    Ok(())
}
pub(crate) fn snapshot_reference(
    value: &DecisionSnapshot,
) -> Result<SnapshotReference, TransactionError> {
    value.validate()?;
    Ok(SnapshotReference {
        database: DatabaseScope {
            namespace: value
                .scope
                .namespace()
                .parse()
                .map_err(|_| DecisionError::Scope)?,
            database: value
                .scope
                .database()
                .parse()
                .map_err(|_| DecisionError::Scope)?,
        },
        snapshot: value.snapshot.parse().map_err(|_| DecisionError::Invalid)?,
        revision: orven_core::Revision::from_bytes(value.revision),
    })
}
pub(crate) fn decision_snapshot(
    value: &CatalogSnapshot,
) -> Result<DecisionSnapshot, TransactionError> {
    Ok(DecisionSnapshot {
        scope: crate::dependency_scope(value.source_branch())?,
        snapshot: value.reference().snapshot.as_str().into(),
        revision: value.reference().revision.to_bytes(),
    })
}
pub(crate) fn destination_roots(
    roots: &CatalogRoots,
) -> Result<Vec<DecisionRootBinding>, TransactionError> {
    let mut result = Vec::new();
    for (key, root) in roots.entries() {
        if key.kind() == RootKind::Internal && key.name().starts_with("dc_") {
            continue;
        }
        result.push(DecisionRootBinding {
            kind: match key.kind() {
                RootKind::Collection => 0,
                RootKind::Index => 1,
                RootKind::Internal => 2,
            },
            name: key.name().into(),
            local: root.local().encode()?,
        });
    }
    Ok(result)
}
pub(crate) fn ensure_production<R: PageReader + ?Sized>(
    transaction: &Transaction<'_, '_, R>,
    registry: &RootRegistry,
) -> Result<(), TransactionError> {
    if !transaction.uses_registry(registry)
        || registry
            .entry(transaction.identity().branch())?
            .is_none_or(|e| e.metadata().kind() != orven_branch::BranchKind::Main)
    {
        return Err(DecisionError::Scope.into());
    }
    Ok(())
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn read_decision_record(
        &mut self,
        id: &DecisionId,
        cancel: &CancellationToken,
    ) -> Result<Option<DecisionRecord>, TransactionError> {
        decision_scope(id, self.identity().branch())?;
        let value = self
            .read_bytes(
                &decision_root("records")?,
                &id.storage_key()?,
                MAXIMUM_DECISION_BYTES,
                cancel,
            )?
            .map(|b| DecisionRecord::decode(&b))
            .transpose()?;
        if value.as_ref().is_some_and(|v| v.id != *id) {
            return Err(DecisionError::Encoding.into());
        }
        Ok(value)
    }
    pub(crate) fn save_decision_record(
        &mut self,
        record: &DecisionRecord,
        cancel: &CancellationToken,
    ) -> Result<crate::PendingDecision, TransactionError> {
        decision_scope(&record.id, self.identity().branch())?;
        self.stage_internal(
            &decision_root("records")?,
            &record.id.storage_key()?,
            Some(&record.encode()?),
            cancel,
        )?;
        Ok(crate::PendingDecision::new(self, record))
    }
}
