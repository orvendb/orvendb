use crate::{BoundScript, ErrorCode, ExecutionError, ParsedOperation, execution_error::failure};
use orven_branch::{BranchIdentity, RootPin, RootPinKind, RootRegistry};
use orven_core::{cancellation::CancellationToken, identifier::SnapshotId, value::DocumentValue};

#[derive(Clone)]
pub struct PinnedSelection {
    pin: std::sync::Arc<RootPin>,
    branch: BranchIdentity,
    historical: bool,
}
impl PinnedSelection {
    pub fn pin(&self) -> &RootPin {
        &self.pin
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn historical(&self) -> bool {
        self.historical
    }
    pub fn require_writable(&self) -> Result<(), ExecutionError> {
        if self.historical {
            Err(failure(ErrorCode::ReadOnlySnapshot))
        } else {
            Ok(())
        }
    }
    pub(crate) fn shared_pin(&self) -> std::sync::Arc<RootPin> {
        self.pin.clone()
    }
    pub(crate) fn retained(pin: std::sync::Arc<RootPin>, branch: BranchIdentity) -> Self {
        Self {
            pin,
            branch,
            historical: true,
        }
    }
    pub fn live(
        registry: &RootRegistry,
        branch: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        Ok(Self {
            pin: std::sync::Arc::new(registry.pin_reader(branch, cancel)?),
            branch: branch.clone(),
            historical: false,
        })
    }
    pub fn snapshot(
        registry: &RootRegistry,
        branch: &BranchIdentity,
        id: &SnapshotId,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        let references = registry.references(branch.database(), 4096, cancel)?;
        let mut found = None;
        for reference in &references {
            crate::lexer::check_cancel(cancel, 0)?;
            if reference.kind() == RootPinKind::NamedSnapshot
                && reference.snapshot().is_some_and(|s| &s.snapshot == id)
            {
                if found.is_some_and(|previous| Some(previous) != reference.snapshot())
                    || reference.branch() != Some(branch)
                {
                    return Err(failure(ErrorCode::SnapshotMismatch));
                }
                found = reference.snapshot();
            }
        }
        let reference = found.ok_or_else(|| failure(ErrorCode::SnapshotMismatch))?;
        let pin = registry.pin_snapshot(reference, cancel)?;
        if pin.root().store_id() != branch.store_id() || pin.reference().branch() != Some(branch) {
            return Err(failure(ErrorCode::SnapshotMismatch));
        }
        Ok(Self {
            pin: std::sync::Arc::new(pin),
            branch: branch.clone(),
            historical: true,
        })
    }
}
impl BoundScript<'_, '_> {
    pub fn pin_read(
        &self,
        statement: usize,
        registry: &RootRegistry,
        branch: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<PinnedSelection, ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let read = match statement
            .checked_sub(1)
            .and_then(|i| self.script.statements().get(i))
            .map(|s| s.parsed())
        {
            Some(ParsedOperation::DocumentRead(read) | ParsedOperation::DocumentExplain(read)) => {
                read
            }
            _ => return Err(failure(ErrorCode::ExecutionUnsupported)),
        };
        if let Some(id) = read.snapshot {
            let DocumentValue::String(id) = self.value(id)? else {
                return Err(self.bad(id).into());
            };
            let id = id
                .parse()
                .map_err(|_| failure(ErrorCode::SnapshotMismatch))?;
            PinnedSelection::snapshot(registry, branch, &id, cancel)
        } else {
            PinnedSelection::live(registry, branch, cancel)
        }
    }
}
