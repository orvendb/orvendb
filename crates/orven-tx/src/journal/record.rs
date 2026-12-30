use std::{collections::HashSet, num::NonZeroU64};

use orven_branch::{BranchHead, BranchIdentity};
use orven_core::{clock::Timestamp, identifier::TransactionId, page::PageId};
use orven_storage::{decode_page_id, encode_page_id, tree::TreeRoot};

use super::{
    JournalError,
    encoding::{Decoder, Encoder},
};

pub const MAX_JOURNAL_RECORD_BYTES: usize = 1_048_576;
pub const MAX_ALLOCATION_RECORD_PAGES: usize = 16384;
pub(super) const FRAME_HEADER_BYTES: usize = 28;

pub(super) fn frame_length(bytes: &[u8]) -> Result<usize, JournalError> {
    let prefix = bytes.get(..24).ok_or(JournalError::Incomplete)?;
    let checksum = u32::from_le_bytes(
        bytes
            .get(24..28)
            .ok_or(JournalError::Incomplete)?
            .try_into()
            .map_err(|_| JournalError::Corruption)?,
    );
    if crc32fast::hash(prefix) != checksum {
        return Err(JournalError::Corruption);
    }
    let length = u32::from_le_bytes(
        prefix
            .get(12..16)
            .ok_or(JournalError::Incomplete)?
            .try_into()
            .map_err(|_| JournalError::Corruption)?,
    ) as usize;
    if length > MAX_JOURNAL_RECORD_BYTES - 32 {
        return Err(JournalError::Limit);
    }
    Ok(length + 32)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalHeader {
    base: TreeRoot,
    base_sequence: u64,
}
impl JournalHeader {
    pub fn new(base: TreeRoot) -> Self {
        Self {
            base,
            base_sequence: 0,
        }
    }
    pub fn after_checkpoint(base: TreeRoot, base_sequence: u64) -> Self {
        Self {
            base,
            base_sequence,
        }
    }
    pub fn base_commit_sequence(&self) -> u64 {
        self.base_sequence
    }
    pub fn base_catalog(&self) -> &TreeRoot {
        &self.base
    }
    pub fn encode(&self) -> Result<Vec<u8>, JournalError> {
        let mut payload = Encoder(Vec::new());
        payload.root(&self.base)?;
        if self.base_sequence != 0 {
            payload.u64(self.base_sequence)?;
        }
        frame(b"ORVJNL01", 0, 0, &payload.0)
    }
    pub fn decode(bytes: &[u8]) -> Result<(Self, usize), JournalError> {
        let (kind, sequence, payload, used) = unframe(bytes, b"ORVJNL01")?;
        if kind != 0 || sequence != 0 {
            return Err(JournalError::Corruption);
        }
        let mut input = Decoder(payload);
        let base = input.root()?;
        let base_sequence = if input.0.is_empty() { 0 } else { input.u64()? };
        input.finish()?;
        Ok((
            Self {
                base,
                base_sequence,
            },
            used,
        ))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JournalBody {
    Begin {
        catalog: TreeRoot,
        head: BranchHead,
        clock: Timestamp,
    },
    Allocations {
        pages: Vec<PageId>,
    },
    Roots {
        catalog: TreeRoot,
        head: BranchHead,
    },
    Commit {
        begin_sequence: NonZeroU64,
        roots_sequence: NonZeroU64,
        commit_sequence: NonZeroU64,
    },
    Abort {
        begin_sequence: NonZeroU64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalRecord {
    pub sequence: NonZeroU64,
    pub transaction: TransactionId,
    pub branch: BranchIdentity,
    pub body: JournalBody,
}

impl JournalRecord {
    pub fn encode(&self) -> Result<Vec<u8>, JournalError> {
        let mut payload = Encoder(Vec::new());
        payload.text(self.transaction.as_str())?;
        let branch = self.branch.encode().map_err(|_| JournalError::Scope)?;
        payload.raw(&(branch.len() as u16).to_le_bytes())?;
        payload.raw(&branch)?;
        let kind = match &self.body {
            JournalBody::Begin {
                catalog,
                head,
                clock,
            } => {
                self.check_roots(catalog, head)?;
                payload.root(catalog)?;
                payload.head(head)?;
                payload.raw(&clock.unix_micros().to_le_bytes())?;
                1
            }
            JournalBody::Allocations { pages } => {
                validate_pages(pages)?;
                payload.raw(&(pages.len() as u32).to_le_bytes())?;
                for page in pages {
                    payload.raw(&encode_page_id(*page).map_err(|_| JournalError::Corruption)?)?;
                }
                2
            }
            JournalBody::Roots { catalog, head } => {
                self.check_roots(catalog, head)?;
                payload.root(catalog)?;
                payload.head(head)?;
                3
            }
            JournalBody::Commit {
                begin_sequence,
                roots_sequence,
                commit_sequence,
            } => {
                if begin_sequence >= roots_sequence || roots_sequence >= &self.sequence {
                    return Err(JournalError::Sequence);
                }
                payload.u64(begin_sequence.get())?;
                payload.u64(roots_sequence.get())?;
                payload.u64(commit_sequence.get())?;
                4
            }
            JournalBody::Abort { begin_sequence } => {
                if begin_sequence >= &self.sequence {
                    return Err(JournalError::Sequence);
                }
                payload.u64(begin_sequence.get())?;
                5
            }
        };
        frame(b"ORVJREC1", kind, self.sequence.get(), &payload.0)
    }

    fn check_roots(&self, catalog: &TreeRoot, head: &BranchHead) -> Result<(), JournalError> {
        for root in [catalog, head.root()] {
            if root.store_id() != self.branch.store_id()
                || root.database() != self.branch.database()
                || root.page_size() != catalog.page_size()
            {
                return Err(JournalError::Scope);
            }
        }
        Ok(())
    }

    pub fn decode(bytes: &[u8]) -> Result<(Self, usize), JournalError> {
        let (kind, sequence, payload, used) = unframe(bytes, b"ORVJREC1")?;
        let sequence = NonZeroU64::new(sequence).ok_or(JournalError::Sequence)?;
        let mut input = Decoder(payload);
        let transaction = input
            .text()?
            .parse()
            .map_err(|_| JournalError::Corruption)?;
        let branch = input.branch()?;
        let body = match kind {
            1 => JournalBody::Begin {
                catalog: input.root()?,
                head: input.head()?,
                clock: Timestamp::from_unix_micros(i64::from_le_bytes(
                    input
                        .take(8)?
                        .try_into()
                        .map_err(|_| JournalError::Corruption)?,
                )),
            },
            2 => {
                let count = u32::from_le_bytes(
                    input
                        .take(4)?
                        .try_into()
                        .map_err(|_| JournalError::Corruption)?,
                ) as usize;
                if count == 0 || count > MAX_ALLOCATION_RECORD_PAGES || input.0.len() != count * 16
                {
                    return Err(JournalError::Limit);
                }
                let mut pages = Vec::new();
                pages.try_reserve_exact(count)?;
                for _ in 0..count {
                    pages.push(
                        decode_page_id(input.take(16)?).map_err(|_| JournalError::Corruption)?,
                    );
                }
                validate_pages(&pages)?;
                JournalBody::Allocations { pages }
            }
            3 => JournalBody::Roots {
                catalog: input.root()?,
                head: input.head()?,
            },
            4 => JournalBody::Commit {
                begin_sequence: input.nonzero()?,
                roots_sequence: input.nonzero()?,
                commit_sequence: input.nonzero()?,
            },
            5 => JournalBody::Abort {
                begin_sequence: input.nonzero()?,
            },
            _ => return Err(JournalError::Version),
        };
        input.finish()?;
        let record = Self {
            sequence,
            transaction,
            branch,
            body,
        };
        match &record.body {
            JournalBody::Begin { catalog, head, .. } | JournalBody::Roots { catalog, head } => {
                record.check_roots(catalog, head)?
            }
            JournalBody::Commit {
                begin_sequence,
                roots_sequence,
                ..
            } if begin_sequence >= roots_sequence || roots_sequence >= &sequence => {
                return Err(JournalError::Sequence);
            }
            JournalBody::Abort { begin_sequence } if begin_sequence >= &sequence => {
                return Err(JournalError::Sequence);
            }
            _ => {}
        }
        Ok((record, used))
    }
}

fn validate_pages(pages: &[PageId]) -> Result<(), JournalError> {
    if pages.is_empty() || pages.len() > MAX_ALLOCATION_RECORD_PAGES {
        return Err(JournalError::Limit);
    }
    let mut slots = HashSet::new();
    slots.try_reserve(pages.len())?;
    for page in pages {
        if !slots.insert(page.slot) {
            return Err(JournalError::Corruption);
        }
    }
    Ok(())
}

fn frame(
    magic: &[u8; 8],
    kind: u8,
    sequence: u64,
    payload: &[u8],
) -> Result<Vec<u8>, JournalError> {
    let mut output = Encoder(Vec::new());
    output.raw(magic)?;
    output.raw(&1u16.to_le_bytes())?;
    output.raw(&[kind, 0])?;
    output.raw(
        &u32::try_from(payload.len())
            .map_err(|_| JournalError::Limit)?
            .to_le_bytes(),
    )?;
    output.u64(sequence)?;
    output.raw(&crc32fast::hash(&output.0).to_le_bytes())?;
    output.raw(payload)?;
    output.raw(&crc32fast::hash(&output.0).to_le_bytes())?;
    Ok(output.0)
}

fn unframe<'a>(
    bytes: &'a [u8],
    magic: &[u8; 8],
) -> Result<(u8, u64, &'a [u8], usize), JournalError> {
    let mut input = Decoder(bytes);
    if input.take(8)? != magic {
        return Err(JournalError::Corruption);
    }
    if input.take(2)? != 1u16.to_le_bytes() {
        return Err(JournalError::Version);
    }
    let kind = *input.take(1)?.first().ok_or(JournalError::Incomplete)?;
    if input.take(1)? != [0] {
        return Err(JournalError::Version);
    }
    let count = u32::from_le_bytes(
        input
            .take(4)?
            .try_into()
            .map_err(|_| JournalError::Corruption)?,
    ) as usize;
    if count > MAX_JOURNAL_RECORD_BYTES - 32 {
        return Err(JournalError::Limit);
    }
    let sequence = input.u64()?;
    let checksum = u32::from_le_bytes(
        input
            .take(4)?
            .try_into()
            .map_err(|_| JournalError::Corruption)?,
    );
    if checksum != crc32fast::hash(bytes.get(..24).ok_or(JournalError::Incomplete)?) {
        return Err(JournalError::Corruption);
    }
    let payload = input.take(count)?;
    let checksum = u32::from_le_bytes(
        input
            .take(4)?
            .try_into()
            .map_err(|_| JournalError::Corruption)?,
    );
    if checksum
        != crc32fast::hash(
            bytes
                .get(..count + FRAME_HEADER_BYTES)
                .ok_or(JournalError::Incomplete)?,
        )
    {
        return Err(JournalError::Corruption);
    }
    Ok((kind, sequence, payload, count + 32))
}
