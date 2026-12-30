use crate::{
    CatalogError, CatalogName, RootKey, RootKind,
    codec::{Decoder, Encoder},
};
use orven_core::{Revision, clock::Timestamp, identifier::CollectionId, scope::DatabaseScope};
use std::num::NonZeroU64;

pub fn collection_metadata_root() -> Result<RootKey, CatalogError> {
    RootKey::new(RootKind::Internal, "orven_collections_v1")
}
pub fn collection_metadata_key(id: &CollectionId) -> Vec<u8> {
    let mut key = vec![b'C'];
    key.extend_from_slice(id.as_str().as_bytes());
    key
}
pub fn collection_name_key(name: &CatalogName) -> Vec<u8> {
    let mut key = vec![b'c'];
    key.extend_from_slice(name.as_str().as_bytes());
    key
}
#[derive(Clone, Copy)]
pub enum CollectionSelector<'a> {
    Id(&'a CollectionId),
    Name(&'a CatalogName),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CollectionMetadata {
    scope: DatabaseScope,
    id: CollectionId,
    name: CatalogName,
    revision: Revision,
    created_at: Timestamp,
    version: NonZeroU64,
    retired: bool,
}
impl CollectionMetadata {
    pub fn new(
        scope: DatabaseScope,
        id: CollectionId,
        name: CatalogName,
        revision: Revision,
        created_at: Timestamp,
    ) -> Result<Self, CatalogError> {
        if !crate::database::valid_id(id.as_str(), "cl_") {
            return Err(CatalogError::Key);
        }
        Ok(Self {
            scope,
            id,
            name,
            revision,
            created_at,
            version: NonZeroU64::MIN,
            retired: false,
        })
    }
    pub fn scope(&self) -> &DatabaseScope {
        &self.scope
    }
    pub fn id(&self) -> &CollectionId {
        &self.id
    }
    pub fn name(&self) -> &CatalogName {
        &self.name
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }
    pub fn metadata_version(&self) -> NonZeroU64 {
        self.version
    }
    pub fn is_retired(&self) -> bool {
        self.retired
    }
    pub fn data_root_key(&self) -> Result<RootKey, CatalogError> {
        RootKey::new(RootKind::Collection, self.id.as_str())
    }
    pub fn renamed(&self, name: CatalogName, revision: Revision) -> Result<Self, CatalogError> {
        if self.retired {
            return Err(CatalogError::Missing);
        }
        if self.name == name || self.revision == revision {
            return Err(CatalogError::Duplicate);
        }
        let mut renamed = self.clone();
        renamed.name = name;
        renamed.revision = revision;
        renamed.version = self
            .version
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(CatalogError::Limit)?;
        Ok(renamed)
    }
    pub fn retired(&self, revision: Revision) -> Result<Self, CatalogError> {
        if self.retired {
            return Err(CatalogError::Missing);
        }
        if self.revision == revision {
            return Err(CatalogError::Duplicate);
        }
        let mut retired = self.clone();
        retired.retired = true;
        retired.revision = revision;
        retired.version = self
            .version
            .get()
            .checked_add(1)
            .and_then(NonZeroU64::new)
            .ok_or(CatalogError::Limit)?;
        Ok(retired)
    }
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        let mut out = Encoder::new(b"ORCL");
        for text in [
            self.scope.namespace.as_str(),
            self.scope.database.as_str(),
            self.id.as_str(),
            self.name.as_str(),
        ] {
            out.text(text)?;
        }
        out.raw(&self.revision.to_bytes())?;
        out.raw(&self.created_at.unix_micros().to_le_bytes())?;
        out.raw(&self.version.get().to_le_bytes())?;
        out.raw(&[u8::from(self.retired)])?;
        Ok(out.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, CatalogError> {
        let mut input = Decoder::new(bytes, b"ORCL")?;
        let namespace = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        let database = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        let id = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        let name = CatalogName::new(input.text()?).map_err(|_| CatalogError::Encoding)?;
        let revision = Revision::try_from(input.raw(16)?).map_err(|_| CatalogError::Encoding)?;
        let created_at = Timestamp::from_unix_micros(i64::from_le_bytes(
            input
                .raw(8)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ));
        let version = NonZeroU64::new(u64::from_le_bytes(
            input
                .raw(8)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ))
        .ok_or(CatalogError::Encoding)?;
        let retired = match input.raw(1)? {
            [0] => false,
            [1] => true,
            _ => return Err(CatalogError::Encoding),
        };
        input.finish()?;
        let mut record = Self::new(
            DatabaseScope {
                namespace,
                database,
            },
            id,
            name,
            revision,
            created_at,
        )
        .map_err(|_| CatalogError::Encoding)?;
        record.version = version;
        record.retired = retired;
        Ok(record)
    }
}
