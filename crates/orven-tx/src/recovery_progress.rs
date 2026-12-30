use std::num::NonZeroU64;

use orven_core::cancellation::CancellationToken;
use orven_storage::AppendAllocator;

use crate::{
    Checkpoint, RecoveredState, RecoveryLimits, TransactionError,
    journal::{Journal, JournalIo},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryStage {
    Starting,
    JournalExamined,
    RootsValidated,
    Ready,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryProgress {
    pub stage: RecoveryStage,
    pub examined_records: u64,
    pub examined_bytes: u64,
    pub checkpoint_generation: Option<NonZeroU64>,
    pub validated_pages: usize,
    pub page_reads: u64,
    pub reserved_slots: u64,
}
impl Default for RecoveryProgress {
    fn default() -> Self {
        Self {
            stage: RecoveryStage::Starting,
            examined_records: 0,
            examined_bytes: 0,
            checkpoint_generation: None,
            validated_pages: 0,
            page_reads: 0,
            reserved_slots: 0,
        }
    }
}
impl RecoveredState {
    pub fn progress(&self) -> RecoveryProgress {
        RecoveryProgress {
            stage: RecoveryStage::Ready,
            examined_records: self.validated.plan.records,
            examined_bytes: self.validated.plan.bytes,
            checkpoint_generation: self.validated.plan.checkpoint,
            validated_pages: self.validated.pages.len(),
            page_reads: self.validated.reads,
            reserved_slots: self.reserved_slots(),
        }
    }
}
impl<I: JournalIo> Journal<I> {
    pub fn recover_state(
        &mut self,
        checkpoint: Option<&Checkpoint>,
        allocator: &AppendAllocator<'_>,
        limits: RecoveryLimits,
        cancel: &CancellationToken,
        mut report: impl FnMut(RecoveryProgress),
    ) -> Result<RecoveredState, TransactionError> {
        let mut progress = RecoveryProgress::default();
        let started = std::time::Instant::now();
        let result = (|| {
            report(progress);
            let plan = self.replay(checkpoint, cancel)?;
            progress.stage = RecoveryStage::JournalExamined;
            progress.examined_records = plan.records;
            progress.examined_bytes = plan.bytes;
            progress.checkpoint_generation = plan.checkpoint;
            report(progress);
            let validated = plan.validate_roots(allocator, limits, cancel)?;
            progress.stage = RecoveryStage::RootsValidated;
            progress.validated_pages = validated.pages.len();
            progress.page_reads = validated.reads;
            report(progress);
            let state = validated.reconstruct_allocator(allocator, cancel)?;
            progress = state.progress();
            report(progress);
            Ok(state)
        })();
        self.metrics.recovery(started, result.is_err(), progress);
        result
    }
}
