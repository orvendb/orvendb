use orven_branch::BranchIdentity;
use orven_core::{clock::ClockContext, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use crate::{AggregateSpec, EvaluationQuery, FilterOp, ReferenceError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SemanticScope {
    pub authorization: [u8; 16],
    pub schema: u64,
    pub policy: u64,
    pub lifecycle: u64,
    pub dependencies: u64,
    pub visibility: u64,
    pub format: u32,
}
impl SemanticScope {
    pub fn validate(self) -> Result<(), ReferenceError> {
        if self.authorization == [0; 16] {
            return Err(ReferenceError::Scope);
        }
        if self.format != 1 {
            return Err(ReferenceError::Unsupported);
        }
        Ok(())
    }
}
#[derive(Clone, Eq, PartialEq)]
pub struct BaselineIdentity {
    pub(crate) snapshot: SnapshotReference,
    pub(crate) branch: BranchIdentity,
    pub(crate) root: TreeRoot,
    pub(crate) operation: Vec<u8>,
    pub(crate) semantics: SemanticScope,
    pub(crate) clock: ClockContext,
}
impl BaselineIdentity {
    pub fn snapshot(&self) -> &SnapshotReference {
        &self.snapshot
    }
    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn semantics(&self) -> SemanticScope {
        self.semantics
    }
    pub fn clock(&self) -> ClockContext {
        self.clock
    }
    pub fn same_operation(&self, other: &Self) -> bool {
        self.operation == other.operation
            && self.semantics == other.semantics
            && self.clock == other.clock
            && self.branch.store_id() == other.branch.store_id()
            && self.branch.database() == other.branch.database()
    }
}
fn part(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ReferenceError> {
    let len = u32::try_from(bytes.len()).map_err(|_| ReferenceError::Limit)?;
    if out.len().saturating_add(bytes.len()).saturating_add(4) > 2_097_152 {
        return Err(ReferenceError::Limit);
    }
    out.try_reserve_exact(bytes.len() + 4)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}
impl EvaluationQuery {
    pub fn normalized_operation(&self) -> Result<Vec<u8>, ReferenceError> {
        use orven_core::value::DocumentValue;
        let mut out = Vec::new();
        part(&mut out, b"ORVEN-EVAL-1")?;
        part(&mut out, self.collection().name().as_bytes())?;
        match self.aggregate() {
            AggregateSpec::Count => part(&mut out, &[0])?,
            AggregateSpec::Sum { field } => {
                part(&mut out, &[1])?;
                part(&mut out, field.as_bytes())?;
            }
        }
        for op in self.filter().operations() {
            match op {
                FilterOp::True => part(&mut out, &[0])?,
                FilterOp::False => part(&mut out, &[1])?,
                FilterOp::Exists(field) => {
                    part(&mut out, &[2])?;
                    part(&mut out, field.as_bytes())?;
                }
                FilterOp::IsNull(field) => {
                    part(&mut out, &[3])?;
                    part(&mut out, field.as_bytes())?;
                }
                FilterOp::And => part(&mut out, &[4])?,
                FilterOp::Or => part(&mut out, &[5])?,
                FilterOp::Not => part(&mut out, &[6])?,
                FilterOp::Compare {
                    field,
                    comparison,
                    value,
                } => {
                    part(&mut out, &[7, *comparison as u8])?;
                    part(&mut out, field.as_bytes())?;
                    let value = if crate::numeric::is_exact(value) {
                        DocumentValue::Decimal(crate::numeric::exact(value)?)
                    } else {
                        value.clone()
                    };
                    let row = crate::ScanRow::new(
                        b"v",
                        std::collections::BTreeMap::from([("v".into(), value)]),
                    )?;
                    part(&mut out, &row.encode()?)?;
                }
            }
        }
        Ok(out)
    }
}
