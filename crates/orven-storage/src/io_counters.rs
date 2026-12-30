use std::io::{self, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::DirectoryError;

#[derive(Default)]
pub(crate) struct StorageIoCounters {
    reads: AtomicU64,
    read_bytes: AtomicU64,
    read_failures: AtomicU64,
    read_interruptions: AtomicU64,
    writes: AtomicU64,
    write_bytes: AtomicU64,
    write_failures: AtomicU64,
    write_interruptions: AtomicU64,
    file_syncs: AtomicU64,
    file_sync_failures: AtomicU64,
    directory_syncs: AtomicU64,
    directory_sync_failures: AtomicU64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageIoStats {
    pub data_read_operations: u64,
    pub data_bytes_read: u64,
    pub data_read_failures: u64,
    pub data_read_interruptions: u64,
    pub data_write_operations: u64,
    pub data_bytes_written: u64,
    pub data_write_failures: u64,
    pub data_write_interruptions: u64,
    pub explicit_file_sync_attempts: u64,
    pub explicit_file_sync_failures: u64,
    pub explicit_directory_sync_attempts: u64,
    pub explicit_directory_sync_failures: u64,
}

#[derive(Clone)]
pub struct StorageIoMonitor {
    counters: Arc<StorageIoCounters>,
}

impl StorageIoMonitor {
    pub(crate) fn new(counters: Arc<StorageIoCounters>) -> Self {
        Self { counters }
    }
    pub fn snapshot(&self) -> StorageIoStats {
        self.counters.snapshot()
    }
}

fn add(counter: &AtomicU64, amount: u64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(amount))
    });
}

impl StorageIoCounters {
    pub(crate) fn snapshot(&self) -> StorageIoStats {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        StorageIoStats {
            data_read_operations: read(&self.reads),
            data_bytes_read: read(&self.read_bytes),
            data_read_failures: read(&self.read_failures),
            data_read_interruptions: read(&self.read_interruptions),
            data_write_operations: read(&self.writes),
            data_bytes_written: read(&self.write_bytes),
            data_write_failures: read(&self.write_failures),
            data_write_interruptions: read(&self.write_interruptions),
            explicit_file_sync_attempts: read(&self.file_syncs),
            explicit_file_sync_failures: read(&self.file_sync_failures),
            explicit_directory_sync_attempts: read(&self.directory_syncs),
            explicit_directory_sync_failures: read(&self.directory_sync_failures),
        }
    }

    pub(crate) fn observe_read(&self, result: &io::Result<usize>) {
        add(&self.reads, 1);
        match result {
            Ok(bytes) => add(&self.read_bytes, *bytes as u64),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                add(&self.read_interruptions, 1)
            }
            Err(_) => add(&self.read_failures, 1),
        }
    }

    fn observe_write(&self, result: &io::Result<usize>) {
        add(&self.writes, 1);
        match result {
            Ok(bytes) => add(&self.write_bytes, *bytes as u64),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                add(&self.write_interruptions, 1)
            }
            Err(_) => add(&self.write_failures, 1),
        }
    }

    pub(crate) fn sync_file(&self, file: &private_fs::PrivateFile) -> Result<(), DirectoryError> {
        add(&self.file_syncs, 1);
        let result = file.sync_all();
        if result.is_err() {
            add(&self.file_sync_failures, 1);
        }
        result.map_err(DirectoryError::Filesystem)
    }

    pub(crate) fn directory_sync(
        &self,
        operation: impl FnOnce() -> Result<(), DirectoryError>,
    ) -> Result<(), DirectoryError> {
        add(&self.directory_syncs, 1);
        let result = operation();
        if result.is_err() {
            add(&self.directory_sync_failures, 1);
        }
        result
    }
}

pub(crate) struct MeasuredIo<'a, T> {
    inner: &'a mut T,
    counters: &'a StorageIoCounters,
}

impl<'a, T> MeasuredIo<'a, T> {
    pub(crate) fn new(inner: &'a mut T, counters: &'a StorageIoCounters) -> Self {
        Self { inner, counters }
    }
}

impl<T: Read> Read for MeasuredIo<'_, T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let result = self.inner.read(bytes);
        self.counters.observe_read(&result);
        result
    }
}
impl<T: Write> Write for MeasuredIo<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.inner.write(bytes);
        self.counters.observe_write(&result);
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
