use std::num::NonZeroU64;

use orven_core::{Revision, clock::Timestamp, scope::SnapshotReference};

use super::{
    BranchError, BranchHead, BranchIdentity, BranchKind, BranchLineage, BranchMetadata,
    BranchState,
    encoding::{Decoder, Encoder, decode_root, encode_root},
};

#[derive(Clone, Eq, PartialEq)]
pub struct BranchCatalogEntry {
    metadata: BranchMetadata,
    name: String,
}
impl BranchCatalogEntry {
    pub fn new(metadata: BranchMetadata, name: &str) -> Result<Self, BranchError> {
        super::validate_branch_name(name)?;
        if (metadata.kind() == BranchKind::Main) != (name == "main") {
            return Err(BranchError::ProtectedMain);
        }
        let mut copied = String::new();
        copied.try_reserve_exact(name.len())?;
        copied.push_str(name);
        Ok(Self {
            metadata,
            name: copied,
        })
    }
    pub fn metadata(&self) -> &BranchMetadata {
        &self.metadata
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        let metadata = &self.metadata;
        let mut encoder = Encoder::new(b"ORBD")?;
        encode_root(&mut encoder, metadata.head().root())?;
        encoder.raw(&metadata.identity().bytes()?)?;
        encoder.raw(&[match metadata.kind() {
            BranchKind::Main => 1,
            BranchKind::Working => 2,
        }])?;
        encoder.raw(&[match metadata.state() {
            BranchState::Active => 1,
            BranchState::Sealed => 2,
            BranchState::Promoting => 3,
            BranchState::Promoted => 4,
            BranchState::DeletionPending => 5,
            BranchState::Deleted => 6,
        }])?;
        encoder.raw(&metadata.creation_order().get().to_le_bytes())?;
        encoder.raw(&metadata.created_at().unix_micros().to_le_bytes())?;
        encoder.raw(&metadata.head().revision().to_bytes())?;
        encoder.raw(&metadata.head().generation().get().to_le_bytes())?;
        match (metadata.lineage().parent(), metadata.lineage().base()) {
            (Some(parent), Some(base)) => {
                encoder.raw(&[1])?;
                encoder.raw(&parent.bytes()?)?;
                encoder.text(base.snapshot.as_str())?;
                encoder.raw(&base.revision.to_bytes())?;
            }
            (None, None) => encoder.raw(&[0])?,
            _ => return Err(BranchError::InvalidMetadata),
        }
        encoder.text(&self.name)?;
        Ok(encoder.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        if bytes.len() > 2048 {
            return Err(BranchError::InvalidEncoding);
        }
        let mut decoder = Decoder::new(bytes, b"ORBD")?;
        let root = decode_root(&mut decoder)?;
        let identity = BranchIdentity::from_bytes(
            root.store_id().clone(),
            root.database().clone(),
            decoder
                .raw(16)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        )?;
        let kind = match decoder.raw(1)? {
            [1] => BranchKind::Main,
            [2] => BranchKind::Working,
            _ => return Err(BranchError::InvalidEncoding),
        };
        let state = match decoder.raw(1)? {
            [1] => BranchState::Active,
            [2] => BranchState::Sealed,
            [3] => BranchState::Promoting,
            [4] => BranchState::Promoted,
            [5] => BranchState::DeletionPending,
            [6] => BranchState::Deleted,
            _ => return Err(BranchError::InvalidEncoding),
        };
        let order = NonZeroU64::new(u64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ))
        .ok_or(BranchError::InvalidEncoding)?;
        let time = Timestamp::from_unix_micros(i64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ));
        let revision =
            Revision::try_from(decoder.raw(16)?).map_err(|_| BranchError::InvalidEncoding)?;
        let generation = NonZeroU64::new(u64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ))
        .ok_or(BranchError::InvalidEncoding)?;
        let lineage = match decoder.raw(1)? {
            [0] => BranchLineage::initial(),
            [1] => {
                let parent = BranchIdentity::from_bytes(
                    identity.store_id().clone(),
                    identity.database().clone(),
                    decoder
                        .raw(16)?
                        .try_into()
                        .map_err(|_| BranchError::InvalidEncoding)?,
                )?;
                let snapshot = decoder
                    .text(128)?
                    .parse()
                    .map_err(|_| BranchError::InvalidEncoding)?;
                let revision = Revision::try_from(decoder.raw(16)?)
                    .map_err(|_| BranchError::InvalidEncoding)?;
                BranchLineage::derived(
                    parent,
                    SnapshotReference {
                        database: identity.database().clone(),
                        snapshot,
                        revision,
                    },
                )?
            }
            _ => return Err(BranchError::InvalidEncoding),
        };
        let name = decoder.text(63)?;
        let metadata = BranchMetadata::new(
            identity,
            kind,
            lineage,
            BranchHead::new(root, revision, generation),
            order,
            time,
            state,
        )
        .map_err(|_| BranchError::InvalidEncoding)?;
        let entry = Self::new(metadata, name).map_err(|_| BranchError::InvalidEncoding)?;
        decoder.finish()?;
        Ok(entry)
    }
}
impl std::fmt::Debug for BranchCatalogEntry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BranchCatalogEntry")
            .field("identity", self.metadata.identity())
            .field("name_bytes", &self.name.len())
            .finish_non_exhaustive()
    }
}
