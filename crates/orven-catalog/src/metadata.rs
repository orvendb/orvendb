use crate::{
    CatalogError, RootKey, RootKind,
    codec::{Decoder, Encoder},
};
use orven_core::{Revision, clock::Timestamp, identifier::NamespaceId, scope::DatabaseScope};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CatalogName(String);
impl CatalogName {
    pub fn new(name: &str) -> Result<Self, CatalogError> {
        let _: NamespaceId = name.parse().map_err(|_| CatalogError::Key)?;
        if ["orven", "system", "information_schema"]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved))
            || name.get(..6).is_some_and(|prefix| {
                prefix.eq_ignore_ascii_case("orven_") || prefix.eq_ignore_ascii_case("orven-")
            })
        {
            return Err(CatalogError::ReservedName);
        }
        let mut copied = String::new();
        copied.try_reserve_exact(name.len())?;
        copied.push_str(name);
        Ok(Self(copied))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
pub fn directory_scope() -> Result<DatabaseScope, CatalogError> {
    Ok(DatabaseScope {
        namespace: "orven_system".parse().map_err(|_| CatalogError::Encoding)?,
        database: "catalog".parse().map_err(|_| CatalogError::Encoding)?,
    })
}
pub fn directory_root_key() -> Result<RootKey, CatalogError> {
    RootKey::new(RootKind::Internal, "orven_directory_v1")
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NamespaceMetadata {
    id: NamespaceId,
    revision: Revision,
    created_at: Timestamp,
}
impl NamespaceMetadata {
    pub fn new(
        id: NamespaceId,
        revision: Revision,
        created_at: Timestamp,
    ) -> Result<Self, CatalogError> {
        CatalogName::new(id.as_str())?;
        Ok(Self {
            id,
            revision,
            created_at,
        })
    }
    pub fn id(&self) -> &NamespaceId {
        &self.id
    }
    pub fn revision(&self) -> Revision {
        self.revision
    }
    pub fn created_at(&self) -> Timestamp {
        self.created_at
    }
    pub fn key(id: &NamespaceId) -> Vec<u8> {
        let mut key = vec![b'N'];
        key.extend_from_slice(id.as_str().as_bytes());
        key
    }
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        let mut out = Encoder::new(b"ORNS");
        out.text(self.id.as_str())?;
        out.raw(&self.revision.to_bytes())?;
        out.raw(&self.created_at.unix_micros().to_le_bytes())?;
        Ok(out.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, CatalogError> {
        let mut input = Decoder::new(bytes, b"ORNS")?;
        let id = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        let revision = Revision::try_from(input.raw(16)?).map_err(|_| CatalogError::Encoding)?;
        let created_at = Timestamp::from_unix_micros(i64::from_le_bytes(
            input
                .raw(8)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ));
        input.finish()?;
        Self::new(id, revision, created_at).map_err(|_| CatalogError::Encoding)
    }
}
