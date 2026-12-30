use orven_core::{Revision, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use super::{
    BranchError, BranchIdentity, BranchMetadata,
    encoding::{Decoder, Encoder, decode_root, encode_root},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogSnapshot {
    source: BranchIdentity,
    reference: SnapshotReference,
    root: TreeRoot,
}
impl CatalogSnapshot {
    pub fn new(
        source: BranchIdentity,
        reference: SnapshotReference,
        root: TreeRoot,
    ) -> Result<Self, BranchError> {
        if source.store_id() != root.store_id()
            || source.database() != root.database()
            || &reference.database != root.database()
        {
            return Err(BranchError::ScopeMismatch);
        }
        Ok(Self {
            source,
            reference,
            root,
        })
    }
    pub fn source_branch(&self) -> &BranchIdentity {
        &self.source
    }
    pub fn reference(&self) -> &SnapshotReference {
        &self.reference
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn check_base(&self, metadata: &BranchMetadata) -> Result<(), BranchError> {
        if metadata.lineage().parent() != Some(&self.source)
            || metadata.lineage().base() != Some(&self.reference)
            || metadata.identity().store_id() != self.root.store_id()
            || metadata.identity().database() != self.root.database()
            || metadata.head().root().page_size() != self.root.page_size()
        {
            return Err(BranchError::InvalidSnapshot);
        }
        if metadata.head().generation() == std::num::NonZeroU64::MIN
            && !metadata.head().root().same_version(&self.root)
        {
            return Err(BranchError::InvalidSnapshot);
        }
        Ok(())
    }
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        let mut encoder = Encoder::new(b"ORSN")?;
        encode_root(&mut encoder, &self.root)?;
        encoder.raw(&self.source.bytes()?)?;
        encoder.text(self.reference.snapshot.as_str())?;
        encoder.raw(&self.reference.revision.to_bytes())?;
        Ok(encoder.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut decoder = Decoder::new(bytes, b"ORSN")?;
        let root = decode_root(&mut decoder)?;
        let source = BranchIdentity::from_bytes(
            root.store_id().clone(),
            root.database().clone(),
            decoder
                .raw(16)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        )?;
        let snapshot = decoder
            .text(128)?
            .parse()
            .map_err(|_| BranchError::InvalidEncoding)?;
        let revision =
            Revision::try_from(decoder.raw(16)?).map_err(|_| BranchError::InvalidEncoding)?;
        decoder.finish()?;
        Self::new(
            source,
            SnapshotReference {
                database: root.database().clone(),
                snapshot,
                revision,
            },
            root,
        )
    }
}
