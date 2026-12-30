use orven_branch::RootRegistry;
use orven_core::cancellation::CancellationToken;
use orven_storage::AppendAllocator;

use crate::{
    Checkpoint, RecoveredState, RecoveryLimits, RecoveryProgress, TransactionError,
    journal::{Journal, JournalIo},
};

pub enum RecoveryOpen {
    Ready(Box<RecoveredState>),
    ReadOnly {
        error: TransactionError,
        progress: RecoveryProgress,
    },
}
pub struct RecoveryRequest<'a, 'store> {
    pub checkpoint: Option<&'a Checkpoint>,
    pub allocator: &'a AppendAllocator<'store>,
    pub limits: RecoveryLimits,
    pub existing_authority: Option<&'a RootRegistry>,
}
impl<I: JournalIo> Journal<I> {
    pub fn recover_guarded(
        &mut self,
        request: RecoveryRequest<'_, '_>,
        cancel: &CancellationToken,
        mut report: impl FnMut(RecoveryProgress),
    ) -> RecoveryOpen {
        let mut last = RecoveryProgress::default();
        if let Some(registry) = request.existing_authority
            && let Err(error) = registry.disable_writes()
        {
            self.poisoned = true;
            return RecoveryOpen::ReadOnly {
                error: error.into(),
                progress: last,
            };
        }
        let result = self.recover_state(
            request.checkpoint,
            request.allocator,
            request.limits,
            cancel,
            |progress| {
                last = progress;
                report(progress);
            },
        );
        match result {
            Ok(state) => RecoveryOpen::Ready(Box::new(state)),
            Err(error) => {
                self.poisoned = true;
                RecoveryOpen::ReadOnly {
                    error,
                    progress: last,
                }
            }
        }
    }
}
