use std::{collections::TryReserveError, error::Error as StdError, fmt};

use orven_core::ErrorKind;
use orven_storage::tree::TreeRoot;
mod codec;
mod collection;
mod schema;
pub use collection::{
    CollectionMetadata, CollectionSelector, collection_metadata_key, collection_metadata_root,
    collection_name_key,
};
pub use schema::{CollectionSchema, schema_active_key, schema_root_key, schema_version_key};
mod database;
pub use database::{DatabaseMetadata, database_key, database_prefix};
mod metadata;
mod serialization;
mod view;
pub use metadata::{CatalogName, NamespaceMetadata, directory_root_key, directory_scope};
pub use view::{CatalogCursor, CatalogPage, CatalogView};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RootKind {
    Collection,
    Index,
    Internal,
}
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RootKey {
    kind: RootKind,
    name: String,
}
impl RootKey {
    pub fn new(kind: RootKind, name: &str) -> Result<Self, CatalogError> {
        if name.is_empty()
            || name.len() > 128
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(CatalogError::Key);
        }
        let mut copied = String::new();
        copied.try_reserve_exact(name.len())?;
        copied.push_str(name);
        Ok(Self { kind, name: copied })
    }
    pub fn kind(&self) -> RootKind {
        self.kind
    }
    pub fn name(&self) -> &str {
        &self.name
    }
}
pub struct CatalogRoots {
    context: TreeRoot,
    entries: Vec<(RootKey, TreeRoot)>,
}
impl CatalogRoots {
    pub fn new(context: &TreeRoot) -> Self {
        Self {
            context: context.clone(),
            entries: Vec::new(),
        }
    }
    pub fn context(&self) -> &TreeRoot {
        &self.context
    }
    pub fn entries(&self) -> impl Iterator<Item = (&RootKey, &TreeRoot)> {
        self.entries.iter().map(|(key, root)| (key, root))
    }
    pub fn get(&self, key: &RootKey) -> Option<&TreeRoot> {
        self.entries
            .binary_search_by(|(entry, _)| entry.cmp(key))
            .ok()
            .and_then(|index| self.entries.get(index))
            .map(|(_, root)| root)
    }
    pub fn set(&mut self, key: RootKey, root: TreeRoot) -> Result<(), CatalogError> {
        self.check(&root)?;
        match self.entries.binary_search_by(|(entry, _)| entry.cmp(&key)) {
            Ok(index) => self.entries.get_mut(index).ok_or(CatalogError::Encoding)?.1 = root,
            Err(index) => {
                if self.entries.len() >= 1024 {
                    return Err(CatalogError::Limit);
                }
                self.entries.try_reserve(1)?;
                self.entries.insert(index, (key, root));
            }
        }
        Ok(())
    }
    pub fn remove(&mut self, key: &RootKey) -> Option<TreeRoot> {
        self.entries
            .binary_search_by(|(entry, _)| entry.cmp(key))
            .ok()
            .map(|index| self.entries.remove(index).1)
    }
    fn check(&self, root: &TreeRoot) -> Result<(), CatalogError> {
        if root.store_id() != self.context.store_id()
            || root.database() != self.context.database()
            || root.page_size() != self.context.page_size()
        {
            Err(CatalogError::Scope)
        } else {
            Ok(())
        }
    }
}
pub enum CatalogError {
    Document(orven_document::DocumentError),
    Missing,
    Duplicate,
    StaleCursor,
    ReservedName,
    Source(orven_core::Error),
    Key,
    Scope,
    Encoding,
    Version,
    Limit,
    Allocation(TryReserveError),
    Tree(orven_storage::tree::TreeError),
}
impl CatalogError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Document(error) => error.kind(),
            Self::Missing => ErrorKind::NotFound,
            Self::Duplicate | Self::StaleCursor => ErrorKind::Conflict,
            Self::ReservedName => ErrorKind::InvalidInput,
            Self::Source(error) => error.kind(),
            Self::Key => ErrorKind::InvalidInput,
            Self::Scope => ErrorKind::PermissionDenied,
            Self::Encoding => ErrorKind::Corruption,
            Self::Version => ErrorKind::Unsupported,
            Self::Limit | Self::Allocation(_) => ErrorKind::ResourceExhausted,
            Self::Tree(error) => error.kind(),
        }
    }
}
impl fmt::Debug for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "catalog root operation failed: {self:?}")
    }
}
impl StdError for CatalogError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Document(error) => Some(error),
            Self::Source(error) => Some(error),
            Self::Allocation(error) => Some(error),
            Self::Tree(error) => Some(error),
            _ => None,
        }
    }
}
impl From<TryReserveError> for CatalogError {
    fn from(error: TryReserveError) -> Self {
        Self::Allocation(error)
    }
}
impl From<orven_storage::tree::TreeError> for CatalogError {
    fn from(error: orven_storage::tree::TreeError) -> Self {
        Self::Tree(error)
    }
}
