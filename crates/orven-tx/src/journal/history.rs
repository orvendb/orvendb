use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU64,
};

use orven_branch::{BranchHead, BranchIdentity};
use orven_core::{identifier::TransactionId, page::PageId};
use orven_storage::tree::TreeRoot;

use super::{Journal, JournalBody, JournalError, JournalIo};

pub(crate) struct JournalHistory {
    pub(crate) pending_pages: usize,
    pub(crate) outcomes: HashMap<TransactionId, (BranchIdentity, crate::TransactionOutcome, u64)>,
    pub(crate) catalog: TreeRoot,
    pub(crate) last_commit: u64,
    pub(crate) seen: HashSet<TransactionId>,
}
struct Pending {
    sequence: NonZeroU64,
    branch: BranchIdentity,
    base: TreeRoot,
    head: BranchHead,
    pages: HashMap<u64, PageId>,
    roots: Option<(NonZeroU64, TreeRoot, BranchHead)>,
}
impl<I: JournalIo> Journal<I> {
    pub(crate) fn history(&mut self) -> Result<JournalHistory, JournalError> {
        let mut history = JournalHistory {
            pending_pages: 0,
            outcomes: HashMap::new(),
            catalog: self.header.base_catalog().clone(),
            last_commit: self.header.base_commit_sequence(),
            seen: HashSet::new(),
        };
        let mut pending = HashMap::<TransactionId, Pending>::new();
        self.inspect_positions(|record, position| {
            match &record.body {
                JournalBody::Begin { catalog, head, .. } => {
                    history.seen.try_reserve(1)?;
                    if !history.seen.insert(record.transaction.clone()) {
                        return Err(JournalError::Sequence);
                    }
                    if pending.len() >= 1024 {
                        return Err(JournalError::Limit);
                    }
                    if catalog.page_size() != history.catalog.page_size() {
                        return Err(JournalError::Scope);
                    }
                    pending.try_reserve(1)?;
                    pending.insert(
                        record.transaction.clone(),
                        Pending {
                            sequence: record.sequence,
                            branch: record.branch.clone(),
                            base: catalog.clone(),
                            head: head.clone(),
                            pages: HashMap::new(),
                            roots: None,
                        },
                    );
                }
                JournalBody::Allocations { pages } => {
                    history.pending_pages = history
                        .pending_pages
                        .checked_add(pages.len())
                        .filter(|count| *count <= 65_536)
                        .ok_or(JournalError::Limit)?;
                    let tx = pending
                        .get_mut(&record.transaction)
                        .ok_or(JournalError::Corruption)?;
                    if tx.branch != record.branch || tx.roots.is_some() {
                        return Err(JournalError::Corruption);
                    }
                    if tx.pages.len() + pages.len() > 65536 {
                        return Err(JournalError::Limit);
                    }
                    tx.pages.try_reserve(pages.len())?;
                    for page in pages {
                        if tx.pages.insert(page.slot, *page).is_some() {
                            return Err(JournalError::Corruption);
                        }
                    }
                }
                JournalBody::Roots { catalog, head } => {
                    let tx = pending
                        .get_mut(&record.transaction)
                        .ok_or(JournalError::Corruption)?;
                    let catalog_only = head == &tx.head && !catalog.same_version(&tx.base);
                    if tx.branch != record.branch
                        || tx.roots.is_some()
                        || tx.pages.is_empty()
                        || catalog.page_size() != history.catalog.page_size()
                        || (!catalog_only
                            && (tx.head.generation().get().checked_add(1)
                                != Some(head.generation().get())
                                || tx.head.revision() == head.revision()))
                    {
                        return Err(JournalError::Corruption);
                    }
                    for (index, root) in [catalog, head.root()].into_iter().enumerate() {
                        if catalog_only && index == 1 {
                            continue;
                        }
                        if let Some(page) = root.local().page_id()
                            && tx.pages.get(&page.slot) != Some(&page)
                        {
                            return Err(JournalError::Corruption);
                        }
                    }
                    tx.roots = Some((record.sequence, catalog.clone(), head.clone()));
                }
                JournalBody::Commit {
                    begin_sequence,
                    roots_sequence,
                    commit_sequence,
                } => {
                    let tx = pending
                        .remove(&record.transaction)
                        .ok_or(JournalError::Corruption)?;
                    let (roots, catalog, head) = tx.roots.ok_or(JournalError::Corruption)?;
                    history.pending_pages = history
                        .pending_pages
                        .checked_sub(tx.pages.len())
                        .ok_or(JournalError::Corruption)?;
                    if tx.branch != record.branch
                        || tx.sequence != *begin_sequence
                        || roots != *roots_sequence
                        || !tx.base.same_version(&history.catalog)
                        || commit_sequence.get() <= history.last_commit
                    {
                        return Err(JournalError::Sequence);
                    }
                    history.last_commit = commit_sequence.get();
                    history.outcomes.try_reserve(1)?;
                    history.outcomes.insert(
                        record.transaction.clone(),
                        (
                            record.branch.clone(),
                            crate::TransactionOutcome::Committed(Box::new(
                                crate::CommittedOutcome {
                                    sequence: crate::CommitSequence::try_from(
                                        commit_sequence.get(),
                                    )?,
                                    catalog: catalog.clone(),
                                    head,
                                },
                            )),
                            position.end,
                        ),
                    );
                    history.catalog = catalog;
                }
                JournalBody::Abort { begin_sequence } => {
                    let tx = pending
                        .remove(&record.transaction)
                        .ok_or(JournalError::Corruption)?;
                    history.pending_pages = history
                        .pending_pages
                        .checked_sub(tx.pages.len())
                        .ok_or(JournalError::Corruption)?;
                    if tx.branch != record.branch || tx.sequence != *begin_sequence {
                        return Err(JournalError::Corruption);
                    }
                    history.outcomes.try_reserve(1)?;
                    history.outcomes.insert(
                        record.transaction.clone(),
                        (
                            record.branch.clone(),
                            crate::TransactionOutcome::Aborted,
                            position.end,
                        ),
                    );
                }
            }
            Ok(())
        })?;
        Ok(history)
    }
}
