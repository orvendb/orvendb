use crate::{ErrorCode, ExecutionError, PinnedCatalog, QueryBaseline, execution_error::failure};
use orven_core::{RecordId, cancellation::CancellationToken, page::PageReader};
use orven_tx::CommittedChanges;
use std::collections::BTreeSet;
#[derive(Clone, Copy)]
pub struct DeltaCompositionLimits {
    pub maximum_batches: usize,
    pub maximum_branch_hops: usize,
    pub maximum_entries: usize,
    pub maximum_records: usize,
    pub maximum_bytes: usize,
}
impl Default for DeltaCompositionLimits {
    fn default() -> Self {
        Self {
            maximum_batches: 1024,
            maximum_branch_hops: 32,
            maximum_entries: 65536,
            maximum_records: 4096,
            maximum_bytes: 4_194_304,
        }
    }
}
pub struct ComposedDelta {
    pub(crate) keys: BTreeSet<RecordId>,
    pub inspected_entries: usize,
    pub branch_hops: usize,
    pub memory_bytes: usize,
}
impl ComposedDelta {
    pub fn records(&self) -> impl Iterator<Item = &RecordId> {
        self.keys.iter()
    }
}
pub enum DeltaComposition {
    Ready(ComposedDelta),
    Direct(&'static str),
}
impl QueryBaseline {
    pub fn compose_changes<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        changes: &[&CommittedChanges],
        limits: DeltaCompositionLimits,
        cancel: &CancellationToken,
    ) -> Result<DeltaComposition, ExecutionError> {
        if limits.maximum_batches == 0
            || limits.maximum_batches > 4096
            || limits.maximum_branch_hops == 0
            || limits.maximum_branch_hops > 32
            || limits.maximum_entries == 0
            || limits.maximum_entries > 1_000_000
            || limits.maximum_records == 0
            || limits.maximum_records > 65536
            || limits.maximum_bytes < 1024
            || limits.maximum_bytes > 67_108_864
        {
            return Err(failure(ErrorCode::InvalidLimits));
        }
        if changes.len() > limits.maximum_batches {
            return Ok(DeltaComposition::Direct("batch_composition_limit"));
        }
        let data = catalog
            .collection()
            .ok_or(orven_catalog::CatalogError::Missing)?
            .data_root_key()?;
        let mut root = self.pin.root();
        let mut previous = self.pin.reference().branch();
        let mut sequence = 0;
        let mut keys = BTreeSet::new();
        let mut inspected_entries = 0usize;
        let mut branch_hops = 0;
        let mut memory_bytes = 0usize;
        for batch in changes {
            if !batch
                .state_change_eligibility(limits.maximum_records, cancel)?
                .compatible
            {
                return Ok(DeltaComposition::Direct("state_policy_changed"));
            }
            crate::lexer::check_cancel(cancel, 0)?;
            if !batch.before_head().root().same_version(root)
                || batch.commit_sequence().get() <= sequence
                || batch.identity().branch().store_id() != catalog.root().store_id()
                || batch.identity().branch().database() != catalog.root().database()
            {
                return Ok(DeltaComposition::Direct("incomplete_change_chain"));
            }
            if previous != Some(batch.identity().branch()) {
                branch_hops += 1;
                previous = Some(batch.identity().branch());
            }
            if branch_hops > limits.maximum_branch_hops {
                return Ok(DeltaComposition::Direct("ancestor_composition_limit"));
            }
            for entry in batch.entries() {
                crate::lexer::check_cancel(cancel, 0)?;
                inspected_entries = inspected_entries.saturating_add(1);
                if inspected_entries > limits.maximum_entries {
                    return Ok(DeltaComposition::Direct("change_work_limit"));
                }
                if entry.root_key() == &data {
                    let id = std::str::from_utf8(entry.key())
                        .map_err(|_| failure(ErrorCode::InvalidArgument))?
                        .parse::<RecordId>()
                        .map_err(|_| failure(ErrorCode::InvalidArgument))?;
                    if !keys.contains(&id) {
                        memory_bytes = memory_bytes
                            .saturating_add(id.as_str().len())
                            .saturating_add(256);
                    }
                    if keys.len() >= limits.maximum_records && !keys.contains(&id)
                        || memory_bytes > limits.maximum_bytes
                    {
                        return Ok(DeltaComposition::Direct("changed_record_limit"));
                    }
                    keys.insert(id);
                }
            }
            if self.dependency_context.managed() || catalog.dependency_cache_key(cancel)?.managed()
            {
                let derived = match batch.dependency_derived_delta(limits.maximum_records, cancel) {
                    Ok(delta) => delta,
                    Err(error) if error.kind() == orven_core::ErrorKind::Cancelled => {
                        return Err(error.into());
                    }
                    Err(_) => return Ok(DeltaComposition::Direct("dependency_delta_unavailable")),
                };
                if !derived.complete {
                    return Ok(DeltaComposition::Direct("dependency_graph_changed"));
                }
                inspected_entries = inspected_entries.saturating_add(derived.inspected_entries);
                if inspected_entries > limits.maximum_entries {
                    return Ok(DeltaComposition::Direct("dependency_delta_work_limit"));
                }
                for record in derived.records {
                    if record.collection() != data.name() {
                        continue;
                    }
                    let id = record
                        .reference()
                        .map_err(orven_tx::TransactionError::from)?
                        .record()
                        .clone();
                    if !keys.contains(&id) {
                        memory_bytes = memory_bytes
                            .saturating_add(id.as_str().len())
                            .saturating_add(256);
                        if keys.len() >= limits.maximum_records
                            || memory_bytes > limits.maximum_bytes
                        {
                            return Ok(DeltaComposition::Direct("dependency_delta_record_limit"));
                        }
                        keys.insert(id);
                    }
                }
            }
            root = batch.after_head().root();
            sequence = batch.commit_sequence().get();
        }
        if !root.same_version(catalog.root()) {
            return Ok(DeltaComposition::Direct("incomplete_change_chain"));
        }
        Ok(DeltaComposition::Ready(ComposedDelta {
            keys,
            inspected_entries,
            branch_hops,
            memory_bytes,
        }))
    }
}
