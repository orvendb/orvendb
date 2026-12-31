use crate::{
    ExecutionError, ReferenceTraversalOutput,
    result_encoding::{BoundedWriter, write_row},
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
impl ReferenceTraversalOutput {
    pub fn write_canonical_result<W: std::io::Write>(
        &self,
        writer: W,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, ExecutionError> {
        let mut out = BoundedWriter::new(writer, maximum);
        out.raw(b"ORVREFERENCE1")?;
        out.output(&self.source, cancel)?;
        out.raw(&(self.links.len() as u64).to_be_bytes())?;
        for link in &self.links {
            crate::lexer::check_cancel(cancel, 0)?;
            out.raw(&(link.source_index as u64).to_be_bytes())?;
            if let Some(reference) = &link.reference {
                out.raw(&[1])?;
                out.part(&orven_document::encode_value(
                    &V::Reference(Box::new(reference.clone())),
                    orven_document::ValueLimits::default(),
                )?)?;
            } else {
                out.raw(&[0])?;
            }
            if let Some(target) = &link.target {
                out.raw(&[1])?;
                write_row(&mut out, target)?;
            } else {
                out.raw(&[0])?;
            }
        }
        Ok(out.bytes())
    }
}

impl crate::JoinOutput {
    pub fn write_canonical_result<W: std::io::Write>(
        &self,
        writer: W,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, ExecutionError> {
        let mut out = BoundedWriter::new(writer, maximum);
        out.raw(b"ORVJOIN1")?;
        out.output(&self.source, cancel)?;
        out.raw(&(self.targets.len() as u64).to_be_bytes())?;
        for target in &self.targets {
            crate::lexer::check_cancel(cancel, 0)?;
            write_row(&mut out, target)?;
        }
        out.raw(&(self.pairs.len() as u64).to_be_bytes())?;
        for pair in &self.pairs {
            crate::lexer::check_cancel(cancel, 0)?;
            out.raw(&(pair.source_index as u64).to_be_bytes())?;
            if let Some(index) = pair.target_index {
                out.raw(&[1])?;
                out.raw(&(index as u64).to_be_bytes())?;
            } else {
                out.raw(&[0])?;
            }
        }
        Ok(out.bytes())
    }
}
