use crate::{ExecutionError, PinnedCatalog};
use orven_core::{cancellation::CancellationToken, clock::AuthoritativeClock, page::PageReader};
impl<R: PageReader + ?Sized> PinnedCatalog<'_, '_, R> {
    pub fn lifecycle_time(&self) -> &orven_tx::LifecycleReadTime {
        &self.lifecycle_time
    }
    pub fn with_lifecycle_clock(
        mut self,
        clock: &dyn AuthoritativeClock,
        tracker: &orven_tx::lifecycle::ClockTracker,
        cancel: &CancellationToken,
    ) -> Result<Self, ExecutionError> {
        if self.selection().historical() {
            return Ok(self);
        }
        self.lifecycle_time = std::sync::Arc::new(
            orven_tx::DocumentSnapshot::new(self.reader(), self.selection().pin())?
                .capture_lifecycle_time(clock, tracker, cancel)?,
        );
        Ok(self)
    }
}
pub(crate) fn wall_tracker() -> &'static orven_tx::lifecycle::ClockTracker {
    static TRACKER: std::sync::OnceLock<orven_tx::lifecycle::ClockTracker> =
        std::sync::OnceLock::new();
    TRACKER.get_or_init(Default::default)
}

pub(crate) fn metadata_type(path: &crate::FieldPath) -> orven_document::ValueType {
    match path.segments().first() {
        Some(crate::PathSegment::Field(n)) => match n.as_str() {
            "VALID" | "valid" => orven_document::ValueType::Boolean,
            "stateVersion" => orven_document::ValueType::Unsigned,
            "lifecycle" => orven_document::ValueType::Object,
            _ => orven_document::ValueType::String,
        },
        _ => orven_document::ValueType::String,
    }
}
