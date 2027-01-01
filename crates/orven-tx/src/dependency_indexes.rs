use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    dependency_storage::{
        decode_edge, dependency_root, dependency_scope, index_key, index_prefix,
        snapshot_dependency_keys,
    },
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyEdge, DependencyError, DependencyRecord, DependencyValue};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyDirection {
    Sources,
    Dependents,
}
impl DependencyDirection {
    pub(crate) fn root(self) -> &'static str {
        match self {
            Self::Sources => "forward",
            Self::Dependents => "reverse",
        }
    }
    pub(crate) fn record(self, edge: &DependencyEdge) -> &DependencyRecord {
        match self {
            Self::Sources => &edge.definition.target.record,
            Self::Dependents => &edge.definition.source.record,
        }
    }
}
#[derive(Clone)]
pub struct DependencyCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    record: DependencyRecord,
    direction: DependencyDirection,
    after: Vec<u8>,
    transaction: Option<String>,
    generation: u64,
}
pub struct DependencyPage {
    pub edges: Vec<DependencyEdge>,
    pub examined: usize,
    pub next: Option<DependencyCursor>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_dependents(
        &self,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        self.dependency_index(
            DependencyDirection::Dependents,
            record,
            cursor,
            maximum,
            cancel,
        )
    }
    pub fn dependency_sources(
        &self,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        self.dependency_index(
            DependencyDirection::Sources,
            record,
            cursor,
            maximum,
            cancel,
        )
    }
    pub(crate) fn dependency_index(
        &self,
        direction: DependencyDirection,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        record.validate()?;
        if maximum == 0 || maximum > 256 {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.branch())?;
        if record.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        if cursor.is_some_and(|c| {
            c.transaction.is_some()
                || !c.root.same_version(self.root())
                || &c.branch != self.branch()
                || &c.record != record
                || c.direction != direction
        }) {
            return Err(DependencyError::Scope.into());
        }
        let tree = dependency_root(direction.root())?;
        let prefix = index_prefix(record);
        let page = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &tree,
            &prefix,
            cursor.map(|c| c.after.as_slice()),
            maximum,
            cancel,
        )?;
        let examined = page.keys.len();
        let after = page.keys.last().cloned();
        let mut edges = Vec::new();
        let mut bytes = 0usize;
        for key in page.keys {
            let data = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.root(),
                &tree,
                &key,
                65536,
                cancel,
            )?
            .ok_or(DependencyError::Encoding)?;
            bytes = bytes.saturating_add(data.len().saturating_mul(4));
            if bytes > 4_194_304 {
                return Err(DependencyError::Limit.into());
            }
            let name =
                std::str::from_utf8(key.get(prefix.len()..).ok_or(DependencyError::Encoding)?)
                    .map_err(|_| DependencyError::Encoding)?;
            let edge = decode_edge(&data, scope.clone(), name)?;
            if direction.record(&edge) != record
                || index_key(direction.record(&edge), &edge.definition.id) != key
                || self.dependency_edge(&edge.definition.id, cancel)?.as_ref() != Some(&edge)
                || self
                    .dependency_policy_version(&edge.definition.id, edge.policy.version(), cancel)?
                    .as_ref()
                    != Some(&edge)
            {
                return Err(DependencyError::Encoding.into());
            }
            edges.try_reserve(1)?;
            edges.push(edge);
        }
        let next = if page.more {
            Some(DependencyCursor {
                root: self.root().clone(),
                branch: self.branch().clone(),
                record: record.clone(),
                direction,
                after: after.ok_or(DependencyError::Encoding)?,
                transaction: None,
                generation: 0,
            })
        } else {
            None
        };
        Ok(DependencyPage {
            edges,
            examined,
            next,
        })
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_dependents(
        &mut self,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        self.dependency_index(
            DependencyDirection::Dependents,
            record,
            cursor,
            maximum,
            cancel,
        )
    }
    pub fn dependency_sources(
        &mut self,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        self.dependency_index(
            DependencyDirection::Sources,
            record,
            cursor,
            maximum,
            cancel,
        )
    }
    pub(crate) fn dependency_index(
        &mut self,
        direction: DependencyDirection,
        record: &DependencyRecord,
        cursor: Option<&DependencyCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyPage, TransactionError> {
        record.validate()?;
        if maximum == 0 || maximum > 256 {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.identity().branch())?;
        if record.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        if cursor.is_some_and(|c| {
            c.transaction.as_deref() != Some(self.identity().id().as_str())
                || c.generation != self.dependency_generation
                || !c.root.same_version(self.snapshot_root())
                || &c.branch != self.identity().branch()
                || &c.record != record
                || c.direction != direction
        }) {
            return Err(DependencyError::Scope.into());
        }
        let tree = dependency_root(direction.root())?;
        let prefix = index_prefix(record);
        let page = self.dependency_keys(
            &tree,
            &prefix,
            cursor.map(|c| c.after.as_slice()),
            maximum,
            cancel,
        )?;
        let examined = page.keys.len();
        let after = page.keys.last().cloned();
        let mut edges = Vec::new();
        let mut bytes = 0usize;
        for key in page.keys {
            let Some(data) = self.read_bytes(&tree, &key, 65536, cancel)? else {
                continue;
            };
            bytes = bytes.saturating_add(data.len().saturating_mul(4));
            if bytes > 4_194_304 {
                return Err(DependencyError::Limit.into());
            }
            let name =
                std::str::from_utf8(key.get(prefix.len()..).ok_or(DependencyError::Encoding)?)
                    .map_err(|_| DependencyError::Encoding)?;
            let edge = decode_edge(&data, scope.clone(), name)?;
            if direction.record(&edge) != record
                || index_key(direction.record(&edge), &edge.definition.id) != key
                || self.dependency_edge(&edge.definition.id, cancel)?.as_ref() != Some(&edge)
                || self
                    .dependency_policy_version(&edge.definition.id, edge.policy.version(), cancel)?
                    .as_ref()
                    != Some(&edge)
            {
                return Err(DependencyError::Encoding.into());
            }
            edges.try_reserve(1)?;
            edges.push(edge);
        }
        let next = if page.more {
            Some(DependencyCursor {
                root: self.snapshot_root().clone(),
                branch: self.identity().branch().clone(),
                record: record.clone(),
                direction,
                after: after.ok_or(DependencyError::Encoding)?,
                transaction: Some(self.identity().id().as_str().into()),
                generation: self.dependency_generation,
            })
        } else {
            None
        };
        Ok(DependencyPage {
            edges,
            examined,
            next,
        })
    }
}
