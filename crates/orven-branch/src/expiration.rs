use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_storage::tree::LeafValue;

use super::{
    BranchCatalog, BranchError, BranchIdentity, BranchKind, CatalogEdit,
    catalog::{check_identity, inline},
    encoding::{Decoder, Encoder},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpirationPolicy {
    Seal,
    Delete,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchExpiration {
    at: Timestamp,
    policy: ExpirationPolicy,
}
impl BranchExpiration {
    pub fn new(at: Timestamp, policy: ExpirationPolicy) -> Self {
        Self { at, policy }
    }
    pub fn at(self) -> Timestamp {
        self.at
    }
    pub fn policy(self) -> ExpirationPolicy {
        self.policy
    }
    pub(crate) fn encode(self, identity: &BranchIdentity) -> Result<Vec<u8>, BranchError> {
        let mut encoder = Encoder::new(b"ORBX")?;
        encoder.blob(&identity.encode()?)?;
        encoder.raw(&self.at.unix_micros().to_le_bytes())?;
        encoder.raw(&[match self.policy {
            ExpirationPolicy::Seal => 1,
            ExpirationPolicy::Delete => 2,
        }])?;
        Ok(encoder.finish())
    }
    pub(crate) fn decode(bytes: &[u8], identity: &BranchIdentity) -> Result<Self, BranchError> {
        let mut decoder = Decoder::new(bytes, b"ORBX")?;
        if BranchIdentity::decode(decoder.blob(512)?)? != *identity {
            return Err(BranchError::ScopeMismatch);
        }
        let at = Timestamp::from_unix_micros(i64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        ));
        let policy = match decoder.raw(1)? {
            [1] => ExpirationPolicy::Seal,
            [2] => ExpirationPolicy::Delete,
            _ => return Err(BranchError::InvalidEncoding),
        };
        decoder.finish()?;
        Ok(Self { at, policy })
    }
}
pub(crate) fn expiry_key(identity: &BranchIdentity) -> Result<Vec<u8>, BranchError> {
    let mut key = super::catalog::branch_key(identity)?;
    *key.first_mut().ok_or(BranchError::InvalidEncoding)? = b'E';
    Ok(key)
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn expiration(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchExpiration>, BranchError> {
        check_identity(&self.root, identity)?;
        inline(
            self.reader
                .lookup_root(&self.root, &expiry_key(identity)?, cancel)?,
        )?
        .map(|bytes| BranchExpiration::decode(&bytes, identity))
        .transpose()
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn set_expiration(
        &mut self,
        identity: &BranchIdentity,
        expiration: Option<BranchExpiration>,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if entry.metadata().kind() == BranchKind::Main {
            return Err(BranchError::ProtectedMain);
        }
        if !entry.metadata().state().is_readable() {
            return Err(BranchError::InvalidState);
        }
        let key = expiry_key(identity)?;
        let exists = self.tree.lookup(&key, cancel)?.is_some();
        match expiration {
            Some(expiration) => {
                let bytes = expiration.encode(identity)?;
                if exists {
                    self.tree.replace(&key, LeafValue::Inline(&bytes), cancel)?;
                } else {
                    self.tree.insert(&key, LeafValue::Inline(&bytes), cancel)?;
                }
            }
            None if exists => {
                self.tree.remove(&key, cancel)?;
            }
            None => (),
        }
        Ok(())
    }
}
