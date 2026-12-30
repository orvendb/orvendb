use orven_core::cancellation::CancellationToken;
use orven_storage::{ControlFile, encode_page_id};

use crate::{
    ReachabilityMark, ReclamationBudget, SweepReport, TransactionError,
    journal::{
        JournalError, JournalIo,
        encoding::{Decoder, Encoder},
    },
};

pub struct SweepBatch {
    pub report: SweepReport,
    pub resumed_from: u64,
    pub restarted: bool,
}

impl<I: JournalIo> ReachabilityMark<'_, '_, I> {
    fn sweep_boundary(&self) -> Result<Vec<u8>, TransactionError> {
        let mut out = Encoder(Vec::new());
        out.raw(b"ORVSWP01")?;
        out.u64(1)?;
        out.root(self.epoch.root())?;
        out.raw(&self.stream.to_bytes())?;
        out.u64(self.epoch.number())?;
        out.u64(self.watermark.next_slot())?;
        out.u64(self.watermark.last_generation().get())?;
        out.u64(self.journal.records)?;
        out.u64(self.journal.durable)?;
        let mut hash = crc32fast::Hasher::new();
        for page in &self.pages {
            hash.update(&encode_page_id(*page).map_err(orven_core::Error::from)?);
        }
        for (name, bytes) in &self.checkpoints {
            if let ControlFile::Checkpoint { slot, .. } = name {
                hash.update(&[*slot]);
            }
            hash.update(bytes);
        }
        out.raw(&hash.finalize().to_le_bytes())?;
        Ok(out.0)
    }
    pub fn sweep_resumable(
        &mut self,
        budget: ReclamationBudget,
        cancel: &CancellationToken,
    ) -> Result<SweepBatch, TransactionError> {
        budget.validate()?;
        self.verify(cancel)?;
        let boundary = self.sweep_boundary()?;
        let previous = self.controls.read(ControlFile::SweepProgress, 4096)?;
        let mut resumed_from = 0;
        let mut restarted = false;
        if let Some(bytes) = previous {
            if bytes.len() < 16 {
                return Err(JournalError::Corruption.into());
            }
            let (payload, checksum) = bytes.split_at(bytes.len() - 4);
            if crc32fast::hash(payload)
                != u32::from_le_bytes(checksum.try_into().map_err(|_| JournalError::Corruption)?)
            {
                return Err(JournalError::Corruption.into());
            }
            let prefix_length = payload
                .len()
                .checked_sub(8)
                .ok_or(JournalError::Corruption)?;
            let (prefix, cursor) = payload.split_at(prefix_length);
            let mut cursor = Decoder(cursor);
            let next = cursor.u64()?;
            cursor.finish()?;
            if prefix == boundary && next <= self.watermark.next_slot() {
                resumed_from = next;
            } else {
                restarted = true;
            }
        }
        let progress_bytes = boundary.len() as u64 + 12;
        if progress_bytes >= budget.maximum_write_bytes {
            return Err(TransactionError::Limit);
        }
        let mut report = self.sweep_budgeted(
            resumed_from,
            ReclamationBudget {
                maximum_write_bytes: budget.maximum_write_bytes - progress_bytes,
                ..budget
            },
            cancel,
        )?;
        let mut progress = Encoder(boundary);
        progress.u64(if report.complete { 0 } else { report.next_slot })?;
        progress.raw(&crc32fast::hash(&progress.0).to_le_bytes())?;
        self.controls
            .replace(ControlFile::SweepProgress, &progress.0)?;
        report.written_bytes += progress_bytes;
        Ok(SweepBatch {
            report,
            resumed_from,
            restarted,
        })
    }
}
