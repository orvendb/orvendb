use crate::{BoundScript, ExecutionError, PinnedCatalog};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl BoundScript<'_, '_> {
    pub fn lifecycle_scheduler_diagnostics<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cursor: Option<&orven_tx::LifecycleWorkCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<orven_tx::LifecycleSchedulerDiagnostics, ExecutionError> {
        self.require_read_execution(catalog)?;
        Ok(
            orven_tx::DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?
                .lifecycle_scheduler_diagnostics(
                    Some(
                        catalog
                            .collection()
                            .ok_or(orven_catalog::CatalogError::Missing)?
                            .id(),
                    ),
                    catalog.lifecycle_time(),
                    cursor,
                    maximum,
                    cancel,
                )?,
        )
    }
}
