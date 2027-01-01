use crate::{
    DocumentSnapshot, LifecycleReadTime, LifecycleWorkId, TransactionError,
    lifecycle_storage::lifecycle_root,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{LifecycleError, LifecycleValue, LifecycleWork, WorkState};
use orven_storage::tree::{KeyRange, TraversalLimits};
use std::ops::Bound;
#[derive(Clone)]
pub struct LifecycleWorkCursor {
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    after: Vec<u8>,
}
pub struct LifecycleWorkPage {
    pub entries: Vec<(LifecycleWorkId, LifecycleWork)>,
    pub next: Option<LifecycleWorkCursor>,
}
pub struct LifecycleRecoveryPage {
    pub ready: Vec<LifecycleWorkId>,
    pub examined: usize,
    pub next: Option<LifecycleWorkCursor>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_work_page(
        &self,
        cursor: Option<&LifecycleWorkCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleWorkPage, TransactionError> {
        if maximum == 0 || maximum > 256 {
            return Err(LifecycleError::Limit.into());
        }
        if cursor.is_some_and(|c| !c.root.same_version(self.root()) || &c.branch != self.branch()) {
            return Err(LifecycleError::Denied.into());
        }
        let mut entries = Vec::new();
        let mut after = None;
        let Some(root) = orven_catalog::CatalogRoots::lookup(
            self.reader,
            self.root(),
            &lifecycle_root("work")?,
            cancel,
        )?
        else {
            return Ok(LifecycleWorkPage {
                entries,
                next: None,
            });
        };
        let range = self.reader.range_bounded(
            &root,
            KeyRange::new(
                cursor.map_or(Bound::Unbounded, |c| Bound::Excluded(c.after.as_slice())),
                Bound::Unbounded,
            )?,
            TraversalLimits::new(65536)?,
            cancel.clone(),
        )?;
        let mut bytes = 0usize;
        for entry in range {
            cancel.check()?;
            let entry = entry?;
            if entries.len() == maximum {
                return Ok(LifecycleWorkPage {
                    entries,
                    next: Some(LifecycleWorkCursor {
                        root: self.root().clone(),
                        branch: self.branch().clone(),
                        after: after.ok_or(LifecycleError::Encoding)?,
                    }),
                });
            }
            let encoded = match entry.value.as_value() {
                orven_storage::tree::LeafValue::Inline(v) => v.to_vec(),
                orven_storage::tree::LeafValue::Overflow(d) => self.reader.read_overflow(
                    d,
                    orven_storage::tree::OverflowReadLimits::new(65536, d.page_count())?,
                    cancel,
                )?,
            };
            bytes = bytes
                .saturating_add(encoded.len().saturating_mul(3))
                .saturating_add(2048);
            if bytes > 4_194_304 {
                return Err(LifecycleError::Limit.into());
            }
            let work = LifecycleWork::decode(&encoded)?;
            let mut expected = crate::lifecycle_deadlines::deadline_key(
                orven_core::clock::Timestamp::from_unix_micros(work.due_micros),
                &work
                    .collection
                    .parse()
                    .map_err(|_| LifecycleError::Encoding)?,
                &work.record.parse().map_err(|_| LifecycleError::Encoding)?,
            );
            expected.push(0);
            expected.push(if work.kind == orven_lifecycle::WorkKind::Activate {
                0
            } else {
                1
            });
            expected.extend_from_slice(&work.lifecycle_revision);
            if expected != entry.key {
                return Err(LifecycleError::Encoding.into());
            }
            after = Some(entry.key.clone());
            entries.try_reserve(1)?;
            entries.push((
                LifecycleWorkId {
                    branch: self.branch().clone(),
                    key: entry.key,
                },
                work,
            ));
        }
        Ok(LifecycleWorkPage {
            entries,
            next: None,
        })
    }
    pub fn recover_lifecycle_work(
        &self,
        time: &LifecycleReadTime,
        cursor: Option<&LifecycleWorkCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleRecoveryPage, TransactionError> {
        self.check_lifecycle_time(time)?;
        let page = self.lifecycle_work_page(cursor, maximum, cancel)?;
        let examined = page.entries.len();
        let now = time.context().effective_time().unix_micros();
        let ready = page
            .entries
            .into_iter()
            .filter(|(_, w)| {
                w.due_micros <= now
                    && (w.state == WorkState::Pending
                        || w.state == WorkState::Leased && w.lease_until.is_some_and(|t| t <= now))
            })
            .map(|(id, _)| id)
            .collect();
        Ok(LifecycleRecoveryPage {
            ready,
            examined,
            next: page.next,
        })
    }
}
