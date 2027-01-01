use crate::{DocumentSnapshot, MergeConflict, MergeConflictKind, TransactionError};
use orven_catalog::CatalogRoots;
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn policy_differences(
        &self,
        other: &Self,
        cancel: &CancellationToken,
    ) -> Result<Vec<MergeConflict>, TransactionError> {
        self.comparison_scope(other)?;
        let mut conflicts = Vec::new();
        for (kind, names) in [
            (
                MergeConflictKind::LifecyclePolicy,
                &["lc_policies", "lc_active_policy", "lc_records", "lc_clock"][..],
            ),
            (
                MergeConflictKind::DependencyPolicy,
                &[
                    "dp_policies",
                    "dp_edges",
                    "dp_predicates",
                    "dp_predicate_policies",
                    "dp_limits",
                    "dp_states",
                ][..],
            ),
            (
                MergeConflictKind::StatePolicy,
                &[
                    "sm_active",
                    "sm_latest",
                    "sm_versions",
                    "sm_retired",
                    "sm_records",
                ][..],
            ),
        ] {
            for name in names {
                let key = orven_catalog::RootKey::new(orven_catalog::RootKind::Internal, name)?;
                let a = CatalogRoots::lookup(self.reader, self.root(), &key, cancel)?;
                let b = CatalogRoots::lookup(other.reader, other.root(), &key, cancel)?;
                if a != b {
                    conflicts.push(MergeConflict {
                        kind,
                        record: None,
                        detail: (*name).into(),
                    });
                }
            }
        }
        Ok(conflicts)
    }
    pub fn record_policy_differences(
        &self,
        other: &Self,
        collection: &CollectionId,
        record: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Vec<MergeConflict>, TransactionError> {
        self.comparison_scope(other)?;
        let mut conflicts = Vec::new();
        let mut left = self.record_lifecycle(collection, record, cancel)?;
        let mut right = other.record_lifecycle(collection, record, cancel)?;
        for meta in [&mut left, &mut right].into_iter().flatten() {
            meta.document = [0; 16];
            meta.revision = [0; 16];
            meta.event_sequence = 0;
            if meta.state == orven_lifecycle::LifecycleState::Deleted {
                meta.state = orven_lifecycle::LifecycleState::Enabled;
            }
        }
        if left != right {
            conflicts.push(MergeConflict {
                kind: MergeConflictKind::LifecyclePolicy,
                record: Some(record.clone()),
                detail: "Record validity metadata differs; use native lifecycle operations".into(),
            });
        }
        let left = self.record_state(collection, record, cancel)?;
        let right = other.record_state(collection, record, cancel)?;
        let equal = match (&left, &right) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.state == b.state
                    && a.binding.policy == b.binding.policy
                    && a.binding.id.name() == b.binding.id.name()
                    && a.binding.id.collection()? == b.binding.id.collection()?
            }
            _ => false,
        };
        if !equal {
            conflicts.push(MergeConflict {
                kind: MergeConflictKind::StatePolicy,
                record: Some(record.clone()),
                detail: "Protected business state differs; use native state transitions".into(),
            });
        }
        Ok(conflicts)
    }
}
