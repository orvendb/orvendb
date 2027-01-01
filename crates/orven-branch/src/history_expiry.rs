use crate::{
    BranchCatalog, BranchError, BranchIdentity, CommitHistory, HistoryRetention, RootPinKind,
    RootRegistry,
};
use orven_core::{
    cancellation::CancellationToken, clock::Timestamp, page::PageReader, scope::SnapshotReference,
};
use orven_storage::tree::{TreeReader, TreeRoot};
#[derive(Clone)]
pub struct HistoryExpiryCursor {
    catalog: TreeRoot,
    branch: BranchIdentity,
    after: u64,
}
pub struct HistoryExpiryCandidate {
    pub(crate) entry: CommitHistory,
    pub(crate) catalog: TreeRoot,
    pub(crate) policy: HistoryRetention,
}
impl HistoryExpiryCandidate {
    pub fn entry(&self) -> &CommitHistory {
        &self.entry
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn policy(&self) -> HistoryRetention {
        self.policy
    }
}
pub struct HistoryExpiryPage {
    pub eligible: Vec<HistoryExpiryCandidate>,
    pub next: Option<HistoryExpiryCursor>,
    pub examined: usize,
    pub evaluated_at: Timestamp,
}
impl RootRegistry {
    pub(crate) fn snapshot_protected(
        &self,
        reference: &SnapshotReference,
        root: &TreeRoot,
        ignore: Option<u64>,
    ) -> Result<bool, BranchError> {
        let state = self.lock()?;
        Ok(state.pins.iter().any(|(id, p)| {
            Some(*id) != ignore
                && (p.kind() == RootPinKind::Catalog
                    || p.snapshot() == Some(reference)
                    || p.root() == root)
        }) || state.durable.iter().any(|p| {
            matches!(
                p.kind(),
                RootPinKind::DescendantBase | RootPinKind::DecisionSource
            ) && p.snapshot() == Some(reference)
        }))
    }
    pub fn history_expiry_page<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        branch: &BranchIdentity,
        cursor: Option<&HistoryExpiryCursor>,
        cancel: &CancellationToken,
    ) -> Result<HistoryExpiryPage, BranchError> {
        let pin = self.pin_catalog(cancel)?;
        if cursor.is_some_and(|c| c.catalog != *pin.root() || &c.branch != branch) {
            return Err(BranchError::StaleCatalog);
        }
        let catalog = BranchCatalog::open(reader, pin.root(), cancel)?;
        let now = crate::ttl::wall_now()?;
        let Some(policy) = catalog.history_retention(cancel)? else {
            return Ok(HistoryExpiryPage {
                eligible: Vec::new(),
                next: None,
                examined: 0,
                evaluated_at: now,
            });
        };
        let _head = catalog
            .read_entry(branch, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let cutoff = catalog.history_retention_cutoff(branch, policy.keep_last, cancel)?;
        let page = catalog.history_page(
            branch,
            cursor.map(|c| c.after),
            usize::from(policy.maximum_batch),
            cancel,
        )?;
        let examined = page.entries.len();
        let mut eligible = Vec::new();
        for entry in page.entries {
            cancel.check()?;
            let old = entry.recorded_at.is_some_and(|t| {
                (now.unix_micros() as i128) - (t.unix_micros() as i128)
                    >= i128::from(policy.maximum_age_micros)
            });
            if !entry.expired
                && entry.generation < cutoff
                && old
                && catalog
                    .history_holds(entry.snapshot.reference(), cancel)?
                    .is_empty()
                && !self.snapshot_protected(
                    entry.snapshot.reference(),
                    entry.snapshot.root(),
                    pin.id,
                )?
            {
                eligible.push(HistoryExpiryCandidate {
                    entry,
                    catalog: pin.root().clone(),
                    policy,
                });
            }
        }
        Ok(HistoryExpiryPage {
            eligible,
            next: page.next.map(|after| HistoryExpiryCursor {
                catalog: pin.root().clone(),
                branch: branch.clone(),
                after,
            }),
            examined,
            evaluated_at: now,
        })
    }
}

impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub(crate) fn history_retention_cutoff(
        &self,
        branch: &BranchIdentity,
        keep: u64,
        cancel: &CancellationToken,
    ) -> Result<u64, BranchError> {
        if !(1..=65536).contains(&keep) {
            return Err(BranchError::InvalidLimit);
        }
        let mut prefix = vec![b'H'];
        prefix.extend_from_slice(&branch.bytes()?);
        let mut count = 0u64;
        let mut last = 0;
        for item in self
            .reader
            .range_bounded_reverse(
                self.root(),
                orven_storage::tree::KeyRange::prefix(&prefix)?,
                orven_storage::tree::TraversalLimits::new(65536)?,
                cancel.clone(),
            )?
            .take(keep as usize)
        {
            let item = item?;
            let orven_storage::tree::LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let entry = CommitHistory::decode(bytes)?;
            if item.key != crate::history::history_key(branch, entry.generation)?
                || entry.snapshot.source_branch() != branch
            {
                return Err(BranchError::InvalidEncoding);
            }
            count += 1;
            last = entry.generation;
        }
        Ok(if count == keep { last } else { 0 })
    }
}
