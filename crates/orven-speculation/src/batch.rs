use crate::{ExecutionError, WorkContext};

#[derive(Clone, Copy, Debug)]
pub struct BatchLimits {
    maximum_rows: usize,
    maximum_bytes: u64,
}
impl BatchLimits {
    pub fn new(maximum_rows: usize, maximum_bytes: u64) -> Result<Self, ExecutionError> {
        if maximum_rows == 0
            || maximum_rows > 65_536
            || maximum_bytes == 0
            || maximum_bytes > 1_073_741_824
        {
            return Err(ExecutionError::InvalidLimits);
        }
        Ok(Self {
            maximum_rows,
            maximum_bytes,
        })
    }
    pub fn maximum_rows(self) -> usize {
        self.maximum_rows
    }
    pub fn maximum_bytes(self) -> u64 {
        self.maximum_bytes
    }
}
pub struct WorkItem<T> {
    value: T,
    retained_bytes: u64,
    execution_units: u64,
}
impl<T> WorkItem<T> {
    pub fn new(
        value: T,
        retained_bytes: u64,
        execution_units: u64,
    ) -> Result<Self, ExecutionError> {
        if retained_bytes == 0
            || retained_bytes < size_of::<T>() as u64
            || retained_bytes > 1_073_741_824
            || execution_units == 0
        {
            return Err(ExecutionError::InvalidLimits);
        }
        Ok(Self {
            value,
            retained_bytes,
            execution_units,
        })
    }
    pub fn value(&self) -> &T {
        &self.value
    }
    pub fn retained_bytes(&self) -> u64 {
        self.retained_bytes
    }
    pub fn execution_units(&self) -> u64 {
        self.execution_units
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BatchProgress {
    pub rows: u64,
    pub batches: u64,
    pub input_bytes: u64,
    pub peak_buffered_bytes: u64,
}
impl WorkContext {
    pub fn execute_batches<T, I, F>(
        &mut self,
        input: I,
        limits: BatchLimits,
        mut consume: F,
    ) -> Result<BatchProgress, ExecutionError>
    where
        I: IntoIterator<Item = Result<WorkItem<T>, ExecutionError>>,
        F: FnMut(&[WorkItem<T>], &mut WorkContext) -> Result<(), ExecutionError>,
    {
        self.check()?;
        let overhead = (limits.maximum_rows as u64)
            .checked_mul(size_of::<WorkItem<T>>() as u64)
            .ok_or(ExecutionError::MemoryExceeded)?;
        let required = limits
            .maximum_bytes
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(overhead))
            .ok_or(ExecutionError::MemoryExceeded)?;
        if required > self.descriptor().estimate().memory_bytes() {
            return Err(ExecutionError::MemoryExceeded);
        }
        let mut batch = Vec::new();
        batch
            .try_reserve_exact(limits.maximum_rows)
            .map_err(|error| {
                orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
            })?;
        let mut buffered = 0u64;
        let mut progress = BatchProgress {
            peak_buffered_bytes: overhead,
            ..BatchProgress::default()
        };
        let mut input = input.into_iter();
        loop {
            self.check()?;
            let Some(item) = input.next() else { break };
            let item = item?;
            if item.retained_bytes > limits.maximum_bytes {
                return Err(ExecutionError::MemoryExceeded);
            }
            self.charge(item.execution_units)?;
            progress.peak_buffered_bytes = progress
                .peak_buffered_bytes
                .max(overhead + buffered + item.retained_bytes);
            if !batch.is_empty() && buffered + item.retained_bytes > limits.maximum_bytes {
                consume(&batch, self)?;
                progress.rows += batch.len() as u64;
                progress.batches += 1;
                progress.input_bytes = progress
                    .input_bytes
                    .checked_add(buffered)
                    .ok_or(ExecutionError::CostExceeded)?;
                batch.clear();
                buffered = 0;
                self.check()?;
            }
            buffered += item.retained_bytes;
            batch.push(item);
            if batch.len() == limits.maximum_rows {
                consume(&batch, self)?;
                progress.rows += batch.len() as u64;
                progress.batches += 1;
                progress.input_bytes = progress
                    .input_bytes
                    .checked_add(buffered)
                    .ok_or(ExecutionError::CostExceeded)?;
                batch.clear();
                buffered = 0;
            }
        }
        if !batch.is_empty() {
            self.check()?;
            consume(&batch, self)?;
            progress.rows += batch.len() as u64;
            progress.batches += 1;
            progress.input_bytes = progress
                .input_bytes
                .checked_add(buffered)
                .ok_or(ExecutionError::CostExceeded)?;
        }
        Ok(progress)
    }
}
