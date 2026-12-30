use crate::{DocumentScanLimits, DocumentSnapshot, TransactionError, document_scan::document_keys};
use orven_branch::BranchIdentity;
use orven_catalog::{CatalogError, CatalogView, CollectionSelector};
use orven_core::{cancellation::CancellationToken, identifier::CollectionId, page::PageReader};
use orven_document::{DocumentError, ValueLimits, write_json_document};
use orven_storage::tree::TreeRoot;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug)]
pub enum DocumentExportFormat {
    Json,
    Jsonl,
}
#[derive(Clone, Copy, Debug)]
pub struct DocumentExportLimits {
    pub maximum_records: u64,
    pub maximum_examined: u64,
    pub maximum_bytes: u64,
    pub maximum_record_bytes: usize,
    pub scan: DocumentScanLimits,
}
impl Default for DocumentExportLimits {
    fn default() -> Self {
        Self {
            maximum_records: 1_000_000,
            maximum_examined: 1_000_000,
            maximum_bytes: 67_108_864,
            maximum_record_bytes: 8_388_608,
            scan: DocumentScanLimits::default(),
        }
    }
}
pub struct DocumentExportReport {
    pub branch: BranchIdentity,
    pub root: TreeRoot,
    pub collection: CollectionId,
    pub records: u64,
    pub examined: u64,
    pub bytes: u64,
}
struct Output<'a, W: Write> {
    writer: &'a mut W,
    bytes: u64,
    maximum: u64,
    exhausted: bool,
}
impl<W: Write> Write for Output<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.maximum.saturating_sub(self.bytes) {
            self.exhausted = true;
            return Err(io::Error::other("snapshot export limit"));
        }
        let written = self.writer.write(bytes)?;
        self.bytes = self.bytes.saturating_add(written as u64);
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}
impl<W: Write> Output<'_, W> {
    fn fragment(&mut self, bytes: &[u8]) -> Result<(), TransactionError> {
        self.write_all(bytes).map_err(|_| {
            if self.exhausted {
                TransactionError::Limit
            } else {
                DocumentError::InterchangeIo.into()
            }
        })
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn export_documents<W: Write>(
        &self,
        collection: &CollectionId,
        writer: &mut W,
        format: DocumentExportFormat,
        limits: ValueLimits,
        export: DocumentExportLimits,
        cancel: &CancellationToken,
    ) -> Result<DocumentExportReport, TransactionError> {
        limits.validate()?;
        export.scan.validate()?;
        if export.maximum_records == 0
            || export.maximum_records > 1_000_000
            || export.maximum_examined == 0
            || export.maximum_examined > 1_000_000
            || export.maximum_bytes == 0
            || export.maximum_bytes > 1_073_741_824
            || export.maximum_record_bytes == 0
            || export.maximum_record_bytes > 67_108_864
        {
            return Err(TransactionError::Limit);
        }
        cancel.check()?;
        let metadata = CatalogView::new(self.reader, self.root())
            .collection(CollectionSelector::Id(collection), cancel)?
            .ok_or(CatalogError::Missing)?;
        let mut output = Output {
            writer,
            bytes: 0,
            maximum: export.maximum_bytes,
            exhausted: false,
        };
        let array = matches!(format, DocumentExportFormat::Json);
        if array {
            output.fragment(b"[")?;
        }
        let mut report = DocumentExportReport {
            branch: self.branch().clone(),
            root: self.root().clone(),
            collection: collection.clone(),
            records: 0,
            examined: 0,
            bytes: 0,
        };
        let mut after = None;
        loop {
            cancel.check()?;
            let page = document_keys(
                self.reader,
                self.root(),
                &metadata.data_root_key()?,
                after.as_ref(),
                export.scan,
                cancel,
            )?;
            let mut used = 0usize;
            for id in &page.keys {
                cancel.check()?;
                if report.examined >= export.maximum_examined {
                    return Err(TransactionError::Limit);
                }
                let remaining = export
                    .scan
                    .maximum_bytes
                    .saturating_sub(used)
                    .saturating_sub(1024);
                if remaining == 0 {
                    return Err(TransactionError::Limit);
                }
                let record = self
                    .record(
                        collection,
                        id,
                        ValueLimits {
                            maximum_bytes: limits.maximum_bytes.min(remaining),
                            ..limits
                        },
                        cancel,
                    )?
                    .ok_or(CatalogError::Encoding)?;
                report.examined += 1;
                used = used
                    .saturating_add(
                        record
                            .body()
                            .map_or(0, |body| body.footprint().encoded_bytes),
                    )
                    .saturating_add(1024);
                if let Some(body) = record.body() {
                    if report.records >= export.maximum_records {
                        return Err(TransactionError::Limit);
                    }
                    if array && report.records > 0 {
                        output.fragment(b",")?;
                    }
                    if let Err(error) = write_json_document(
                        &mut output,
                        Some(id),
                        body,
                        limits,
                        export.maximum_record_bytes,
                    ) {
                        return Err(if output.exhausted {
                            TransactionError::Limit
                        } else {
                            error.into()
                        });
                    }
                    if !array {
                        output.fragment(b"\n")?;
                    }
                    report.records += 1;
                }
            }
            if !page.more {
                break;
            }
            after = Some(page.keys.last().ok_or(CatalogError::Encoding)?.clone());
        }
        if array {
            output.fragment(b"]")?;
        }
        output.flush().map_err(|_| DocumentError::InterchangeIo)?;
        report.bytes = output.bytes;
        Ok(report)
    }
}
