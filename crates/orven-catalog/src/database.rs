use crate::{
    CatalogError, CatalogName,
    codec::{Decoder, Encoder},
};
use orven_core::{
    Revision,
    clock::Timestamp,
    identifier::{DatabaseId, NamespaceId},
    scope::DatabaseScope,
};
use orven_storage::tree::{LocalTreeRoot, TreeRoot};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DatabaseMetadata {
    scope: DatabaseScope,
    name: CatalogName,
    revision: Revision,
    created_at: Timestamp,
    retired: bool,
    initial_root: TreeRoot,
}
pub fn database_prefix(namespace: &NamespaceId, by_name: bool) -> Vec<u8> {
    let mut key = vec![if by_name { b'd' } else { b'D' }];
    key.extend_from_slice(&(namespace.as_str().len() as u16).to_be_bytes());
    key.extend_from_slice(namespace.as_str().as_bytes());
    key
}
pub fn database_key(namespace: &NamespaceId, value: &str, by_name: bool) -> Vec<u8> {
    let mut key = database_prefix(namespace, by_name);
    key.extend_from_slice(value.as_bytes());
    key
}
impl DatabaseMetadata {
    pub fn new(
        context: &TreeRoot,
        scope: DatabaseScope,
        name: CatalogName,
        revision: Revision,
        created_at: Timestamp,
    ) -> Result<Self, CatalogError> {
        CatalogName::new(scope.namespace.as_str())?;
        if !valid_id(scope.database.as_str(), "db_") {
            return Err(CatalogError::Key);
        }
        let initial_root = TreeRoot::new(
            context.store_id().clone(),
            scope.clone(),
            context.page_size(),
            LocalTreeRoot::empty(),
        );
        Ok(Self {
            scope,
            name,
            revision,
            created_at,
            retired: false,
            initial_root,
        })
    }
    pub fn scope(&self) -> &DatabaseScope {
        &self.scope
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
    pub fn is_retired(&self) -> bool {
        self.retired
    }
    pub fn initial_catalog_root(&self) -> &TreeRoot {
        &self.initial_root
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
        Ok(retired)
    }
    pub fn encode(&self) -> Result<Vec<u8>, CatalogError> {
        let mut out = Encoder::new(b"ORDB");
        out.text(self.scope.namespace.as_str())?;
        out.text(self.scope.database.as_str())?;
        out.text(self.name.as_str())?;
        out.raw(&self.revision.to_bytes())?;
        out.raw(&self.created_at.unix_micros().to_le_bytes())?;
        out.raw(&[u8::from(self.retired)])?;
        let root = crate::serialization::encode(&self.initial_root)?;
        out.raw(&(root.len() as u16).to_le_bytes())?;
        out.raw(&root)?;
        Ok(out.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, CatalogError> {
        let mut input = Decoder::new(bytes, b"ORDB")?;
        let namespace = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        let database: DatabaseId = input.text()?.parse().map_err(|_| CatalogError::Encoding)?;
        if !valid_id(database.as_str(), "db_") {
            return Err(CatalogError::Encoding);
        }
        let name = CatalogName::new(input.text()?).map_err(|_| CatalogError::Encoding)?;
        let revision = Revision::try_from(input.raw(16)?).map_err(|_| CatalogError::Encoding)?;
        let created_at = Timestamp::from_unix_micros(i64::from_le_bytes(
            input
                .raw(8)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ));
        let retired = match input.raw(1)? {
            [0] => false,
            [1] => true,
            _ => return Err(CatalogError::Encoding),
        };
        let length = u16::from_le_bytes(
            input
                .raw(2)?
                .try_into()
                .map_err(|_| CatalogError::Encoding)?,
        ) as usize;
        let initial_root = crate::serialization::decode(input.raw(length)?)?;
        input.finish()?;
        let scope = DatabaseScope {
            namespace,
            database,
        };
        CatalogName::new(scope.namespace.as_str()).map_err(|_| CatalogError::Encoding)?;
        if initial_root.database() != &scope || !initial_root.local().is_empty() {
            return Err(CatalogError::Encoding);
        }
        Ok(Self {
            scope,
            name,
            revision,
            created_at,
            retired,
            initial_root,
        })
    }
}
pub(crate) fn valid_id(value: &str, prefix: &str) -> bool {
    value.len() == prefix.len() + 32
        && value.strip_prefix(prefix).is_some_and(|text| {
            text.bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}
