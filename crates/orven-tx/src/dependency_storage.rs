use crate::{DocumentSnapshot, Transaction, TransactionError};
use orven_branch::BranchIdentity;
use orven_catalog::{RootKey, RootKind};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyEdge, DependencyError, DependencyId, DependencyRecord, DependencyScope,
    DependencyValue,
};
use orven_storage::tree::{KeyRange, TraversalLimits, TreeReader, TreeRoot};
use std::ops::Bound;
pub fn dependency_scope(branch: &BranchIdentity) -> Result<DependencyScope, DependencyError> {
    DependencyScope::new(branch.store_id(), branch.database(), branch.id())
}
pub fn dependency_root(name: &str) -> Result<RootKey, orven_catalog::CatalogError> {
    RootKey::new(RootKind::Internal, &format!("dp_{name}"))
}
pub(crate) fn index_prefix(record: &DependencyRecord) -> Vec<u8> {
    let mut key = record.collection().as_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(record.record().as_bytes());
    key.push(0);
    key
}
pub(crate) fn index_key(record: &DependencyRecord, id: &DependencyId) -> Vec<u8> {
    let mut key = index_prefix(record);
    key.extend_from_slice(id.name().as_bytes());
    key
}
pub(crate) fn policy_key(id: &DependencyId, version: u64) -> Vec<u8> {
    let mut key = id.name().as_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(&version.to_be_bytes());
    key
}
pub(crate) fn decode_edge(
    bytes: &[u8],
    scope: DependencyScope,
    name: &str,
) -> Result<DependencyEdge, TransactionError> {
    let edge =
        DependencyEdge::decode_in_scope(bytes, scope).map_err(|_| DependencyError::Encoding)?;
    if edge.definition.id.name() != name {
        return Err(DependencyError::Encoding.into());
    }
    Ok(edge)
}
pub(crate) struct DependencyKeys {
    pub keys: Vec<Vec<u8>>,
    pub more: bool,
}
pub(crate) fn snapshot_dependency_keys<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    root: &TreeRoot,
    tree: &RootKey,
    prefix: &[u8],
    after: Option<&[u8]>,
    maximum: usize,
    cancel: &CancellationToken,
) -> Result<DependencyKeys, TransactionError> {
    cancel.check()?;
    if maximum == 0 || maximum > 65536 {
        return Err(DependencyError::Limit.into());
    }
    let Some(root) = orven_catalog::CatalogRoots::lookup(reader, root, tree, cancel)? else {
        return Ok(DependencyKeys {
            keys: Vec::new(),
            more: false,
        });
    };
    let mut upper = prefix.to_vec();
    upper.push(255);
    let range = reader.range_bounded(
        &root,
        KeyRange::new(
            after.map_or(Bound::Included(prefix), Bound::Excluded),
            if prefix.is_empty() {
                Bound::Unbounded
            } else {
                Bound::Excluded(upper.as_slice())
            },
        )?,
        TraversalLimits::new(65536)?,
        cancel.clone(),
    )?;
    let mut keys = Vec::new();
    let mut bytes = 0usize;
    for entry in range {
        cancel.check()?;
        let entry = entry?;
        if keys.len() == maximum {
            return Ok(DependencyKeys { keys, more: true });
        }
        bytes = bytes.saturating_add(entry.key.len()).saturating_add(256);
        if bytes > 4_194_304 {
            return Err(DependencyError::Limit.into());
        }
        keys.try_reserve(1)?;
        keys.push(entry.key);
    }
    Ok(DependencyKeys { keys, more: false })
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn dependency_keys(
        &self,
        tree: &RootKey,
        prefix: &[u8],
        after: Option<&[u8]>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<DependencyKeys, TransactionError> {
        let page = snapshot_dependency_keys(
            self.reader(),
            self.snapshot_root(),
            tree,
            prefix,
            after,
            maximum,
            cancel,
        )?;
        let mut keys: std::collections::BTreeSet<_> = page.keys.into_iter().collect();
        let mut more = page.more;
        for entry in self.write_set().iter().filter(|e| {
            e.root_key() == tree && e.key().starts_with(prefix) && after.is_none_or(|a| e.key() > a)
        }) {
            cancel.check()?;
            keys.insert(entry.key().to_vec());
            if keys.len() > maximum {
                keys.pop_last();
                more = true;
            }
        }
        Ok(DependencyKeys {
            keys: keys.into_iter().collect(),
            more,
        })
    }
    pub fn dependency_edge(
        &mut self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyEdge>, TransactionError> {
        id.validate()?;
        let scope = dependency_scope(self.identity().branch())?;
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        self.read_bytes(
            &dependency_root("edges")?,
            id.name().as_bytes(),
            65536,
            cancel,
        )?
        .map(|b| decode_edge(&b, scope, id.name()))
        .transpose()
    }
    pub fn dependency_policy_version(
        &mut self,
        id: &DependencyId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyEdge>, TransactionError> {
        id.validate()?;
        let scope = dependency_scope(self.identity().branch())?;
        if version == 0 {
            return Err(DependencyError::Invalid.into());
        }
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        let edge = self
            .read_bytes(
                &dependency_root("policies")?,
                &policy_key(id, version),
                65536,
                cancel,
            )?
            .map(|b| decode_edge(&b, scope, id.name()))
            .transpose()?;
        if edge.as_ref().is_some_and(|e| e.policy.version() != version) {
            return Err(DependencyError::Policy.into());
        }
        Ok(edge)
    }
    pub(crate) fn dependency_edge_ids(
        &self,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyId>, TransactionError> {
        let page = self.dependency_keys(&dependency_root("edges")?, b"", None, maximum, cancel)?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.identity().branch())?;
        page.keys
            .into_iter()
            .map(|key| {
                let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
                Ok(
                    DependencyId::new(scope.clone(), name)
                        .map_err(|_| DependencyError::Encoding)?,
                )
            })
            .collect()
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_edge(
        &self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyEdge>, TransactionError> {
        id.validate()?;
        let scope = dependency_scope(self.branch())?;
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("edges")?,
            id.name().as_bytes(),
            65536,
            cancel,
        )?
        .map(|b| decode_edge(&b, scope, id.name()))
        .transpose()
    }
    pub fn dependency_policy_version(
        &self,
        id: &DependencyId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyEdge>, TransactionError> {
        id.validate()?;
        let scope = dependency_scope(self.branch())?;
        if version == 0 {
            return Err(DependencyError::Invalid.into());
        }
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        let edge = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("policies")?,
            &policy_key(id, version),
            65536,
            cancel,
        )?
        .map(|b| decode_edge(&b, scope, id.name()))
        .transpose()?;
        if edge.as_ref().is_some_and(|e| e.policy.version() != version) {
            return Err(DependencyError::Policy.into());
        }
        Ok(edge)
    }
}

pub(crate) fn dependency_record(
    branch: &BranchIdentity,
    collection: &orven_core::CollectionId,
    id: &orven_core::RecordId,
) -> Result<DependencyRecord, TransactionError> {
    let scope = dependency_scope(branch)?;
    let reference = orven_core::RecordReference::parse_parts(
        scope.store(),
        scope.namespace(),
        scope.database(),
        collection.as_str(),
        id.as_str(),
    )?;
    Ok(DependencyRecord::new(scope, &reference)?)
}
