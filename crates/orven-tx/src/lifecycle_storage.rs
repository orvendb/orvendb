use orven_catalog::{CatalogError, RootKey, RootKind};
pub fn lifecycle_root(name: &str) -> Result<RootKey, CatalogError> {
    RootKey::new(RootKind::Internal, &format!("lc_{name}"))
}

pub(crate) fn record_key(collection: &str, record: &[u8]) -> Vec<u8> {
    let mut key = collection.as_bytes().to_vec();
    key.push(0);
    key.extend_from_slice(record);
    key
}
