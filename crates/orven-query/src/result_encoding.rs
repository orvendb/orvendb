use crate::{ErrorCode, ExecutionError, QueryOutput, execution_error::failure};
use orven_core::cancellation::CancellationToken;
use std::io::Write;
pub(crate) struct BoundedWriter<W> {
    writer: W,
    bytes: usize,
    maximum: usize,
}
impl<W: Write> BoundedWriter<W> {
    pub(crate) fn new(writer: W, maximum: usize) -> Self {
        Self {
            writer,
            bytes: 0,
            maximum,
        }
    }
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
    pub(crate) fn output(
        &mut self,
        output: &QueryOutput,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        let bytes = output.write_canonical_result(
            &mut self.writer,
            self.maximum.saturating_sub(self.bytes),
            cancel,
        )?;
        self.bytes = self.bytes.saturating_add(bytes);
        Ok(())
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) -> Result<(), ExecutionError> {
        let next = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= self.maximum)
            .ok_or_else(|| failure(ErrorCode::Limit))?;
        self.writer
            .write_all(bytes)
            .map_err(|e| orven_core::Error::with_source(orven_core::ErrorKind::Io, e))?;
        self.bytes = next;
        Ok(())
    }
    pub(crate) fn part(&mut self, bytes: &[u8]) -> Result<(), ExecutionError> {
        self.raw(&(bytes.len() as u64).to_be_bytes())?;
        self.raw(bytes)
    }
}
impl QueryOutput {
    pub fn write_canonical_result<W: Write>(
        &self,
        writer: W,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, ExecutionError> {
        let mut out = BoundedWriter {
            writer,
            bytes: 0,
            maximum,
        };
        out.raw(b"ORVQUERY1")?;
        if let Some(value) = &self.aggregate {
            out.raw(&[1])?;
            out.part(&orven_document::encode_value(
                value,
                orven_document::ValueLimits::default(),
            )?)?;
        } else {
            out.raw(&[0])?;
        }
        out.raw(&(self.rows.len() as u64).to_be_bytes())?;
        for row in &self.rows {
            crate::lexer::check_cancel(cancel, 0)?;
            write_row(&mut out, row)?;
        }
        out.raw(&[u8::from(self.next.is_some())])?;
        crate::lexer::check_cancel(cancel, 0)?;
        Ok(out.bytes)
    }
    pub fn canonical_result_bytes(
        &self,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>, ExecutionError> {
        let mut bytes = Vec::new();
        self.write_canonical_result(&mut bytes, maximum, cancel)?;
        Ok(bytes)
    }
    pub(crate) fn bound_result(
        &mut self,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        self.encoded_result_bytes =
            self.write_canonical_result(std::io::sink(), maximum, cancel)?;
        Ok(())
    }
}

struct JsonCounter {
    bytes: usize,
    maximum: usize,
}
impl Write for JsonCounter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= self.maximum)
            .ok_or_else(|| std::io::Error::other("query response limit"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
pub(crate) fn json_size(
    value: &serde_json::Value,
    maximum: usize,
) -> Result<usize, ExecutionError> {
    let mut writer = JsonCounter { bytes: 0, maximum };
    serde_json::to_writer(&mut writer, value).map_err(|_| failure(ErrorCode::Limit))?;
    Ok(writer.bytes)
}

pub(crate) fn write_row<W: Write>(
    out: &mut BoundedWriter<W>,
    row: &crate::QueryRow,
) -> Result<(), ExecutionError> {
    for field in [
        row.identity.store().as_str(),
        row.identity.database().namespace.as_str(),
        row.identity.database().database.as_str(),
        row.identity.collection().as_str(),
        row.identity.record().as_str(),
    ] {
        out.part(field.as_bytes())?;
    }
    out.raw(&row.revision.to_bytes())?;
    if let Some(schema) = row.schema {
        out.raw(&[1])?;
        out.raw(&schema.version().get().to_be_bytes())?;
        out.raw(&schema.revision().to_bytes())?;
    } else {
        out.raw(&[0])?;
    }
    out.part(&orven_document::encode_value(
        &row.body,
        orven_document::ValueLimits::default(),
    )?)?;
    Ok(())
}
