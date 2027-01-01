use crate::catalog::{check_identity, inline};
use crate::{
    BranchCatalog, BranchError, BranchIdentity, CatalogEdit, CatalogSnapshot, RootPinKind,
    RootReference,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, scope::SnapshotReference};
use orven_storage::tree::{LeafValue, TraversalLimits};
fn key(
    owner: &BranchIdentity,
    decision: &str,
    reference: &SnapshotReference,
) -> Result<Vec<u8>, BranchError> {
    if decision.len() != 35
        || !decision.starts_with("dc_")
        || !decision.as_bytes().get(3..).is_some_and(|s| {
            s.iter()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
        })
    {
        return Err(BranchError::InvalidIdentifier);
    }
    if &reference.database != owner.database() {
        return Err(BranchError::ScopeMismatch);
    }
    let mut bytes = vec![b'f'];
    bytes.extend_from_slice(&owner.bytes()?);
    bytes.extend_from_slice(decision.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(reference.snapshot.as_str().as_bytes());
    Ok(bytes)
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn retain_decision_snapshot(
        &mut self,
        owner: &BranchIdentity,
        decision: &str,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        check_identity(self.tree.base(), owner)?;
        let entry = self
            .read_entry(owner, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().is_readable() {
            return Err(BranchError::InvalidState);
        }
        let snapshot = self
            .read_snapshot(reference, cancel)?
            .ok_or(BranchError::MissingSnapshot)?;
        let key = key(owner, decision, reference)?;
        if let Some(bytes) = inline(self.tree.lookup(&key, cancel)?)? {
            if CatalogSnapshot::decode(&bytes)? != snapshot {
                return Err(BranchError::InvalidSnapshot);
            }
            return Ok(());
        }
        self.tree
            .insert(&key, LeafValue::Inline(&snapshot.encode()?), cancel)?;
        Ok(())
    }
    pub fn release_decision_snapshot(
        &mut self,
        owner: &BranchIdentity,
        decision: &str,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        check_identity(self.tree.base(), owner)?;
        let key = key(owner, decision, reference)?;
        let snapshot = CatalogSnapshot::decode(
            &inline(self.tree.lookup(&key, cancel)?)?.ok_or(BranchError::MissingSnapshot)?,
        )?;
        if snapshot.reference() != reference {
            return Err(BranchError::InvalidSnapshot);
        }
        self.tree.remove(&key, cancel)?;
        Ok(())
    }
}
pub(crate) fn decision_references<R: PageReader + ?Sized>(
    catalog: &BranchCatalog<'_, '_, R>,
    cancel: &CancellationToken,
) -> Result<Vec<RootReference>, BranchError> {
    let mut references = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut examined = 0usize;
    for entry in catalog
        .reader
        .range_prefix(
            catalog.root(),
            b"f",
            TraversalLimits::new(65536)?,
            cancel.clone(),
        )?
        .take(65537)
    {
        let entry = entry?;
        examined += 1;
        if examined > 65536 {
            return Err(BranchError::RegistryLimit);
        }
        let LeafValue::Inline(bytes) = entry.value.as_value() else {
            return Err(BranchError::InvalidEncoding);
        };
        let snapshot = CatalogSnapshot::decode(bytes)?;
        let owner = BranchIdentity::from_bytes(
            catalog.root().store_id().clone(),
            catalog.root().database().clone(),
            entry
                .key
                .get(1..17)
                .ok_or(BranchError::InvalidEncoding)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        )?;
        let decision =
            std::str::from_utf8(entry.key.get(17..52).ok_or(BranchError::InvalidEncoding)?)
                .map_err(|_| BranchError::InvalidEncoding)?;
        if entry.key != key(&owner, decision, snapshot.reference())?
            || catalog
                .read_snapshot(snapshot.reference(), cancel)?
                .as_ref()
                != Some(&snapshot)
            || catalog
                .read_entry(&owner, cancel)?
                .is_none_or(|e| !e.metadata().state().is_readable())
        {
            return Err(BranchError::InvalidSnapshot);
        }
        if seen.insert((
            owner.bytes()?,
            snapshot.reference().snapshot.as_str().to_owned(),
        )) {
            references.try_reserve(1)?;
            references.push(RootReference {
                kind: RootPinKind::DecisionSource,
                root: snapshot.root().clone(),
                catalog: catalog.root().clone(),
                branch: Some(owner),
                snapshot: Some(snapshot.reference().clone()),
            });
        }
    }
    Ok(references)
}
