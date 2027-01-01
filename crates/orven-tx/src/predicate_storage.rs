use crate::{
    DocumentSnapshot, Transaction, TransactionError,
    dependency_storage::{
        dependency_root, dependency_scope, index_key, policy_key, snapshot_dependency_keys,
    },
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyError, DependencyId, DependencyPredicate};
fn decode(
    bytes: &[u8],
    scope: orven_dependency::DependencyScope,
    id: &DependencyId,
) -> Result<DependencyPredicate, TransactionError> {
    let value = DependencyPredicate::decode_in_scope(bytes, scope)?;
    if &value.definition.id != id {
        return Err(DependencyError::Encoding.into());
    }
    Ok(value)
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn dependency_predicate(
        &self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyPredicate>, TransactionError> {
        use orven_dependency::DependencyValue;
        id.validate()?;
        let scope = dependency_scope(self.branch())?;
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("predicates")?,
            id.name().as_bytes(),
            65536,
            cancel,
        )?
        .map(|b| decode(&b, scope, id))
        .transpose()
    }
    pub fn dependency_predicate_policy_version(
        &self,
        id: &DependencyId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyPredicate>, TransactionError> {
        use orven_dependency::DependencyValue;
        id.validate()?;
        let scope = dependency_scope(self.branch())?;
        if version == 0 {
            return Err(DependencyError::Invalid.into());
        }
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        let value = crate::document_snapshot::snapshot_bytes(
            self.reader,
            self.root(),
            &dependency_root("predicate_policies")?,
            &policy_key(id, version),
            65536,
            cancel,
        )?
        .map(|b| decode(&b, scope, id))
        .transpose()?;
        if value
            .as_ref()
            .is_some_and(|p| p.policy.version() != version)
        {
            return Err(DependencyError::Policy.into());
        }
        Ok(value)
    }
    pub fn dependency_predicates(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyPredicate>, TransactionError> {
        let page = snapshot_dependency_keys(
            self.reader,
            self.root(),
            &dependency_root("predicates")?,
            b"",
            None,
            8192,
            cancel,
        )?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.branch())?;
        let mut values = Vec::new();
        let mut bytes = 0usize;
        for key in page.keys {
            cancel.check()?;
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id = DependencyId::new(scope.clone(), name)?;
            let value = self
                .dependency_predicate(&id, cancel)?
                .ok_or(DependencyError::Encoding)?;
            if self
                .dependency_predicate_policy_version(&id, value.policy.version(), cancel)?
                .as_ref()
                != Some(&value)
            {
                return Err(DependencyError::Policy.into());
            }
            use orven_dependency::DependencyValue;
            bytes = bytes.saturating_add(value.encode()?.len().saturating_mul(3));
            if bytes > 16_777_216 {
                return Err(DependencyError::Limit.into());
            }
            values.push(value);
        }
        Ok(values)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn dependency_predicate(
        &mut self,
        id: &DependencyId,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyPredicate>, TransactionError> {
        use orven_dependency::DependencyValue;
        id.validate()?;
        let scope = dependency_scope(self.identity().branch())?;
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        self.read_bytes(
            &dependency_root("predicates")?,
            id.name().as_bytes(),
            65536,
            cancel,
        )?
        .map(|b| decode(&b, scope, id))
        .transpose()
    }
    pub fn dependency_predicate_policy_version(
        &mut self,
        id: &DependencyId,
        version: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<DependencyPredicate>, TransactionError> {
        use orven_dependency::DependencyValue;
        id.validate()?;
        let scope = dependency_scope(self.identity().branch())?;
        if version == 0 {
            return Err(DependencyError::Invalid.into());
        }
        if id.scope() != &scope {
            return Err(DependencyError::Scope.into());
        }
        let value = self
            .read_bytes(
                &dependency_root("predicate_policies")?,
                &policy_key(id, version),
                65536,
                cancel,
            )?
            .map(|b| decode(&b, scope, id))
            .transpose()?;
        if value
            .as_ref()
            .is_some_and(|p| p.policy.version() != version)
        {
            return Err(DependencyError::Policy.into());
        }
        Ok(value)
    }
    pub fn dependency_predicates(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Vec<DependencyPredicate>, TransactionError> {
        let page =
            self.dependency_keys(&dependency_root("predicates")?, b"", None, 16384, cancel)?;
        if page.more {
            return Err(DependencyError::Limit.into());
        }
        let scope = dependency_scope(self.identity().branch())?;
        let mut values = Vec::new();
        let mut bytes = 0usize;
        for key in page.keys {
            cancel.check()?;
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id = DependencyId::new(scope.clone(), name)?;
            if let Some(value) = self.dependency_predicate(&id, cancel)? {
                use orven_dependency::DependencyValue;
                if self
                    .dependency_predicate_policy_version(&id, value.policy.version(), cancel)?
                    .as_ref()
                    != Some(&value)
                {
                    return Err(DependencyError::Policy.into());
                }
                for (root, key) in [
                    (
                        "predicate_targets",
                        index_key(&value.definition.target, &id),
                    ),
                    ("predicate_collections", collection_key(&value)?),
                ] {
                    let data = self
                        .read_bytes(&dependency_root(root)?, &key, 65536, cancel)?
                        .ok_or(DependencyError::Encoding)?;
                    if decode(&data, scope.clone(), &id)? != value {
                        return Err(DependencyError::Encoding.into());
                    }
                }
                bytes = bytes.saturating_add(value.encode()?.len().saturating_mul(3));
                if bytes > self.limits.maximum_bytes() {
                    return Err(DependencyError::Limit.into());
                }
                values.push(value);
            }
        }
        Ok(values)
    }
}
pub(crate) fn collection_key(predicate: &DependencyPredicate) -> Result<Vec<u8>, TransactionError> {
    let mut key = predicate
        .definition
        .source
        .index
        .collection()?
        .as_str()
        .as_bytes()
        .to_vec();
    key.push(0);
    key.extend_from_slice(predicate.definition.id.name().as_bytes());
    Ok(key)
}
