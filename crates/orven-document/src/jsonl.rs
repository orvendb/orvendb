use crate::{DocumentError, ImportedDocument, JsonLimits, ValueLimits, parse_json_document};
use orven_core::{ErrorKind, cancellation::CancellationToken};
use std::io::BufRead;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JsonlErrorPolicy {
    StopAndDiscardBatch,
    SkipInvalidLines,
}
#[derive(Clone, Copy, Debug)]
pub struct JsonlLimits {
    pub maximum_file_bytes: u64,
    pub maximum_file_lines: u64,
    pub maximum_line_bytes: usize,
    pub maximum_batch_records: usize,
    pub maximum_batch_lines: usize,
    pub maximum_batch_working_bytes: usize,
}
impl Default for JsonlLimits {
    fn default() -> Self {
        Self {
            maximum_file_bytes: 67_108_864,
            maximum_file_lines: 1_000_000,
            maximum_line_bytes: 8_388_608,
            maximum_batch_records: 128,
            maximum_batch_lines: 256,
            maximum_batch_working_bytes: 67_108_864,
        }
    }
}
impl JsonlLimits {
    fn batch_buffer_bytes(self) -> usize {
        self.maximum_batch_records
            .saturating_mul(size_of::<ImportedDocument>())
            .saturating_add(
                self.maximum_batch_lines
                    .saturating_mul(size_of::<JsonlLineError>()),
            )
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        if self.maximum_file_bytes == 0
            || self.maximum_file_bytes > 1_073_741_824
            || self.maximum_file_lines == 0
            || self.maximum_file_lines > 1_000_000
            || self.maximum_line_bytes == 0
            || self.maximum_line_bytes > 16_777_216
            || self.maximum_batch_records == 0
            || self.maximum_batch_records > 256
            || self.maximum_batch_lines == 0
            || self.maximum_batch_lines > 256
            || self.maximum_batch_working_bytes == 0
            || self.maximum_batch_working_bytes > 67_108_864
            || self
                .batch_buffer_bytes()
                .saturating_add(self.maximum_line_bytes.saturating_mul(2))
                > self.maximum_batch_working_bytes
        {
            return Err(DocumentError::Limit);
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub struct JsonlLineError {
    pub line: u64,
    pub byte_offset: u64,
    pub column: Option<usize>,
    pub kind: ErrorKind,
}
#[derive(Clone, Debug)]
pub struct JsonlBatchReport {
    pub first_line: u64,
    pub last_line: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub complete_file: bool,
    pub stopped_on_error: bool,
    pub discarded_records: usize,
    pub errors: Vec<JsonlLineError>,
}
pub struct JsonlBatch {
    records: Vec<ImportedDocument>,
    report: JsonlBatchReport,
}
impl JsonlBatch {
    pub fn records(&self) -> &[ImportedDocument] {
        &self.records
    }
    pub fn report(&self) -> &JsonlBatchReport {
        &self.report
    }
    pub fn into_parts(self) -> (Vec<ImportedDocument>, JsonlBatchReport) {
        (self.records, self.report)
    }
}
pub struct JsonlStream<R: BufRead> {
    reader: R,
    limits: JsonlLimits,
    json: JsonLimits,
    values: ValueLimits,
    policy: JsonlErrorPolicy,
    line: u64,
    offset: u64,
    complete: bool,
    halted: bool,
}
impl<R: BufRead> JsonlStream<R> {
    pub fn new(
        reader: R,
        limits: JsonlLimits,
        json: JsonLimits,
        values: ValueLimits,
        policy: JsonlErrorPolicy,
    ) -> Result<Self, DocumentError> {
        limits.validate()?;
        json.validate()?;
        values.validate()?;
        if limits.maximum_line_bytes > json.maximum_record_bytes
            || limits.maximum_line_bytes.saturating_mul(2) > limits.maximum_batch_working_bytes
        {
            return Err(DocumentError::Limit);
        }
        Ok(Self {
            reader,
            limits,
            json,
            values,
            policy,
            line: 0,
            offset: 0,
            complete: false,
            halted: false,
        })
    }
    pub fn byte_offset(&self) -> u64 {
        self.offset
    }
    pub fn line_number(&self) -> u64 {
        self.line
    }
    pub fn next_batch(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<JsonlBatch>, DocumentError> {
        if self.complete || self.halted {
            return Ok(None);
        }
        let result = self.read_batch(cancel);
        if result.is_err() {
            self.halted = true;
        }
        result.map(Some)
    }
    fn read_batch(&mut self, cancel: &CancellationToken) -> Result<JsonlBatch, DocumentError> {
        let mut batch = JsonlBatch {
            records: Vec::new(),
            report: JsonlBatchReport {
                first_line: self.line + 1,
                last_line: self.line,
                start_offset: self.offset,
                end_offset: self.offset,
                complete_file: false,
                stopped_on_error: false,
                discarded_records: 0,
                errors: Vec::new(),
            },
        };
        batch
            .records
            .try_reserve_exact(self.limits.maximum_batch_records)?;
        batch
            .report
            .errors
            .try_reserve_exact(self.limits.maximum_batch_lines)?;
        let mut used = self.limits.batch_buffer_bytes();
        for _ in 0..self.limits.maximum_batch_lines {
            cancel.check()?;
            if used > 0
                && self.limits.maximum_batch_working_bytes.saturating_sub(used)
                    < self.limits.maximum_line_bytes.saturating_mul(2)
            {
                break;
            }
            let line_offset = self.offset;
            let Some(line) = self.read_line(cancel)? else {
                break;
            };
            self.line += 1;
            if self.line > self.limits.maximum_file_lines {
                return Err(DocumentError::Limit);
            }
            let remaining = self.limits.maximum_batch_working_bytes.saturating_sub(used);
            let json = JsonLimits {
                maximum_working_bytes: self.json.maximum_working_bytes.min(remaining),
                ..self.json
            };
            let parsed = line.and_then(|line| parse_json_document(&line, self.values, json));
            match parsed {
                Ok(record) => {
                    used = used
                        .saturating_add(record.body.footprint().estimated_memory_bytes)
                        .saturating_add(1024);
                    if used > self.limits.maximum_batch_working_bytes {
                        return Err(DocumentError::Limit);
                    }
                    batch.records.push(record);
                }
                Err(error) => {
                    batch.report.errors.push(JsonlLineError {
                        line: self.line,
                        byte_offset: line_offset,
                        column: error.json_location().map(|(_, column)| column),
                        kind: error.kind(),
                    });
                    if self.policy == JsonlErrorPolicy::StopAndDiscardBatch {
                        batch.report.discarded_records = batch.records.len();
                        batch.records.clear();
                        batch.report.stopped_on_error = true;
                        self.halted = true;
                        break;
                    }
                }
            }
            if batch.records.len() >= self.limits.maximum_batch_records {
                break;
            }
        }
        batch.report.last_line = self.line;
        batch.report.end_offset = self.offset;
        batch.report.complete_file = self.complete;
        Ok(batch)
    }
    fn read_line(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<Result<Vec<u8>, DocumentError>>, DocumentError> {
        let mut line = Vec::new();
        let mut oversized = false;
        loop {
            cancel.check()?;
            let available = self
                .reader
                .fill_buf()
                .map_err(|_| DocumentError::InterchangeIo)?;
            if available.is_empty() {
                self.complete = true;
                if line.is_empty() && !oversized {
                    return Ok(None);
                }
                break;
            }
            let length = available
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(available.len(), |index| index + 1);
            let next_offset = self
                .offset
                .checked_add(length as u64)
                .ok_or(DocumentError::Limit)?;
            if next_offset > self.limits.maximum_file_bytes {
                return Err(DocumentError::Limit);
            }
            let piece = available.get(..length).ok_or(DocumentError::Encoding)?;
            let newline = piece.last() == Some(&b'\n');
            let content = if newline {
                piece.get(..length - 1).ok_or(DocumentError::Encoding)?
            } else {
                piece
            };
            if !oversized
                && line.len().saturating_add(content.len()) <= self.limits.maximum_line_bytes
            {
                line.try_reserve(content.len())?;
                line.extend_from_slice(content);
            } else {
                oversized = true;
                line.clear();
            }
            self.reader.consume(length);
            self.offset = next_offset;
            if newline {
                break;
            }
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(Some(if oversized {
            Err(DocumentError::Limit)
        } else {
            Ok(line)
        }))
    }
}
