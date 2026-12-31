use orven_catalog::{CatalogError, RootKey, RootKind};
pub fn lifecycle_root(name: &str) -> Result<RootKey, CatalogError> {
    RootKey::new(RootKind::Internal, &format!("lc_{name}"))
}
