use orven_core::{
    identifier::{BranchId, StoreId},
    scope::DatabaseScope,
};

use super::{
    BranchError,
    encoding::{Decoder, Encoder},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchIdentity {
    store: StoreId,
    database: DatabaseScope,
    id: BranchId,
}

impl BranchIdentity {
    pub fn generate(store: StoreId, database: DatabaseScope) -> Result<Self, BranchError> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(BranchError::Entropy)?;
        Self::from_bytes(store, database, bytes)
    }
    pub fn from_bytes(
        store: StoreId,
        database: DatabaseScope,
        bytes: [u8; 16],
    ) -> Result<Self, BranchError> {
        let id = format!("br_{:032x}", u128::from_be_bytes(bytes))
            .parse()
            .map_err(|_| BranchError::InvalidIdentifier)?;
        Self::from_id(store, database, id)
    }
    pub fn from_id(
        store: StoreId,
        database: DatabaseScope,
        id: BranchId,
    ) -> Result<Self, BranchError> {
        if id.as_str().len() != 35
            || !id.as_str().starts_with("br_")
            || !id.as_str().as_bytes().get(3..).is_some_and(|bytes| {
                bytes
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
            })
        {
            return Err(BranchError::InvalidIdentifier);
        }
        Ok(Self {
            store,
            database,
            id,
        })
    }
    pub fn store_id(&self) -> &StoreId {
        &self.store
    }
    pub fn database(&self) -> &DatabaseScope {
        &self.database
    }
    pub fn id(&self) -> &BranchId {
        &self.id
    }
    pub fn bytes(&self) -> Result<[u8; 16], BranchError> {
        let encoded = self
            .id
            .as_str()
            .get(3..)
            .ok_or(BranchError::InvalidIdentifier)?;
        let value =
            u128::from_str_radix(encoded, 16).map_err(|_| BranchError::InvalidIdentifier)?;
        Ok(value.to_be_bytes())
    }
    pub fn encode(&self) -> Result<Vec<u8>, BranchError> {
        let mut encoder = Encoder::new(b"ORBI")?;
        encoder.text(self.store.as_str())?;
        encoder.text(self.database.namespace.as_str())?;
        encoder.text(self.database.database.as_str())?;
        encoder.raw(&self.bytes()?)?;
        Ok(encoder.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut decoder = Decoder::new(bytes, b"ORBI")?;
        let store = decoder
            .text(128)?
            .parse()
            .map_err(|_| BranchError::InvalidEncoding)?;
        let namespace = decoder
            .text(128)?
            .parse()
            .map_err(|_| BranchError::InvalidEncoding)?;
        let database = decoder
            .text(128)?
            .parse()
            .map_err(|_| BranchError::InvalidEncoding)?;
        let id = decoder
            .raw(16)?
            .try_into()
            .map_err(|_| BranchError::InvalidEncoding)?;
        decoder.finish()?;
        Self::from_bytes(
            store,
            DatabaseScope {
                namespace,
                database,
            },
            id,
        )
    }
}
