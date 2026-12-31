use crate::{ErrorCode, ExecutionError, QueryRow, execution_error::failure};
#[derive(Clone, Copy, Default, Debug, serde::Serialize)]
pub struct QueryMemoryUsage {
    pub peak_charged_bytes: usize,
    pub batch_peak_bytes: usize,
    pub sort_peak_bytes: usize,
    pub aggregate_peak_bytes: usize,
    pub result_peak_bytes: usize,
    pub cache_peak_bytes: usize,
}
#[derive(Clone, Copy)]
pub(crate) enum MemoryClass {
    Batch,
    Sort,
    Aggregate,
    Result,
    Cache,
}
pub(crate) struct QueryMemory {
    current: [usize; 5],
    peaks: [usize; 5],
    peak: usize,
    limit: usize,
}
impl QueryMemory {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            current: [0; 5],
            peaks: [0; 5],
            peak: 0,
            limit,
        }
    }
    pub(crate) fn set(&mut self, class: MemoryClass, bytes: usize) -> Result<(), ExecutionError> {
        let index = class as usize;
        *self
            .current
            .get_mut(index)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))? = bytes;
        let total = self
            .current
            .iter()
            .fold(0usize, |sum, v| sum.saturating_add(*v));
        if total > self.limit {
            return Err(failure(ErrorCode::Limit));
        }
        let peak = self
            .peaks
            .get_mut(index)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        *peak = (*peak).max(bytes);
        self.peak = self.peak.max(total);
        Ok(())
    }
    pub(crate) fn available(&self) -> usize {
        self.limit
            .saturating_sub(self.current.iter().sum::<usize>())
    }
    pub(crate) fn usage(&self) -> QueryMemoryUsage {
        let mut p = self.peaks.iter().copied();
        QueryMemoryUsage {
            peak_charged_bytes: self.peak,
            batch_peak_bytes: p.next().unwrap_or(0),
            sort_peak_bytes: p.next().unwrap_or(0),
            aggregate_peak_bytes: p.next().unwrap_or(0),
            result_peak_bytes: p.next().unwrap_or(0),
            cache_peak_bytes: p.next().unwrap_or(0),
        }
    }
}
pub(crate) fn rows_bytes(rows: &[QueryRow]) -> Result<usize, ExecutionError> {
    rows.iter().try_fold(
        rows.len().saturating_mul(size_of::<QueryRow>()),
        |sum, row| {
            let extra = row
                .lifecycle
                .as_ref()
                .map(|v| {
                    orven_document::measure_value(v, orven_document::ValueLimits::default())
                        .map(|m| m.estimated_memory_bytes)
                })
                .transpose()?
                .unwrap_or(0);
            Ok(sum
                .saturating_add(extra)
                .saturating_add(
                    orven_document::measure_value(
                        &row.body,
                        orven_document::ValueLimits::default(),
                    )?
                    .estimated_memory_bytes,
                )
                .saturating_add(1024))
        },
    )
}

pub(crate) fn lifecycle_bytes(row: &QueryRow) -> Result<usize, ExecutionError> {
    Ok(row
        .lifecycle
        .as_ref()
        .map(|v| {
            orven_document::measure_value(v, orven_document::ValueLimits::default())
                .map(|m| m.estimated_memory_bytes)
        })
        .transpose()?
        .unwrap_or(0))
}
