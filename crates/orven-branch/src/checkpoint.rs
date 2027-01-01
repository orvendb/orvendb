use crate::catalog::inline;
use crate::encoding::{Decoder, Encoder};
use crate::{BranchCatalog, BranchError, BranchIdentity, CatalogEdit, CatalogSnapshot};
use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_storage::tree::LeafValue;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamedCheckpoint {
    pub name: String,
    pub snapshot: CatalogSnapshot,
    pub created_at: Timestamp,
}
pub(crate) fn checkpoint_key(name: &str) -> Result<Vec<u8>, BranchError> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(BranchError::InvalidName);
    }
    let mut key = vec![b'X'];
    key.extend_from_slice(name.as_bytes());
    Ok(key)
}
impl NamedCheckpoint {
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        checkpoint_key(&self.name)?;
        let mut e = Encoder::new(b"ORNC")?;
        e.text(&self.name)?;
        e.blob(&self.snapshot.encode()?)?;
        e.raw(&self.created_at.unix_micros().to_be_bytes())?;
        Ok(e.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut d = Decoder::new(bytes, b"ORNC")?;
        let name = d.text(64)?.to_owned();
        let snapshot = CatalogSnapshot::decode(d.blob(4096)?)?;
        let created_at = Timestamp::from_unix_micros(i64::from_be_bytes(
            d.raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ));
        d.finish()?;
        let value = Self {
            name,
            snapshot,
            created_at,
        };
        value.encode()?;
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn create_named_checkpoint(
        &mut self,
        branch: &BranchIdentity,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<NamedCheckpoint, BranchError> {
        let key = checkpoint_key(name)?;
        if self.tree.lookup(&key, cancel)?.is_some() {
            return Err(BranchError::DuplicateName);
        }
        let checkpoint = NamedCheckpoint {
            name: name.into(),
            snapshot: self.create_snapshot(branch, cancel)?,
            created_at: crate::ttl::wall_now()?,
        };
        let mut reverse = vec![b'Z'];
        reverse.extend_from_slice(checkpoint.snapshot.reference().snapshot.as_str().as_bytes());
        self.tree
            .insert(&reverse, LeafValue::Inline(&key), cancel)?;
        self.tree
            .insert(&key, LeafValue::Inline(&checkpoint.encode()?), cancel)?;
        Ok(checkpoint)
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn named_checkpoint(
        &self,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<NamedCheckpoint>, BranchError> {
        let value = inline(self.reader.lookup_root(
            self.root(),
            &checkpoint_key(name)?,
            cancel,
        )?)?
        .map(|b| NamedCheckpoint::decode(&b))
        .transpose()?;
        if let Some(value) = &value
            && (value.name != name
                || self
                    .read_snapshot(value.snapshot.reference(), cancel)?
                    .as_ref()
                    != Some(&value.snapshot))
        {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(value)
    }
}
