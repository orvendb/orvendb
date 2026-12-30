use orven_core::{cancellation::CancellationToken, page::PageReader, scope::DatabaseScope};
use orven_storage::{
    AllocationOwner, AppendAllocator, PageSizeCandidate,
    tree::{
        EditLimits, FrozenTree, LeafValue, LocalTreeRoot, LookupValue, Mutation, TraversalLimits,
        TreeReader, TreeRoot,
    },
};

use super::{CatalogError, CatalogRoots, RootKey, RootKind};

fn append(bytes: &mut Vec<u8>, part: &[u8]) -> Result<(), CatalogError> {
    bytes.try_reserve(part.len())?;
    bytes.extend_from_slice(part);
    Ok(())
}
fn key_bytes(key: &RootKey) -> Result<Vec<u8>, CatalogError> {
    let mut bytes = Vec::new();
    append(
        &mut bytes,
        &[match key.kind() {
            RootKind::Collection => 1,
            RootKind::Index => 2,
            RootKind::Internal => 3,
        }],
    )?;
    append(&mut bytes, key.name().as_bytes())?;
    Ok(bytes)
}
fn decode_key(bytes: &[u8]) -> Result<RootKey, CatalogError> {
    let kind = match bytes.first() {
        Some(1) => RootKind::Collection,
        Some(2) => RootKind::Index,
        Some(3) => RootKind::Internal,
        _ => return Err(CatalogError::Encoding),
    };
    let name = std::str::from_utf8(bytes.get(1..).ok_or(CatalogError::Encoding)?)
        .map_err(|_| CatalogError::Encoding)?;
    RootKey::new(kind, name).map_err(|_| CatalogError::Encoding)
}
pub(crate) fn encode(root: &TreeRoot) -> Result<Vec<u8>, CatalogError> {
    let mut bytes = Vec::new();
    append(&mut bytes, b"ORCR\x01\0")?;
    for text in [
        root.store_id().as_str(),
        root.database().namespace.as_str(),
        root.database().database.as_str(),
    ] {
        append(&mut bytes, &(text.len() as u16).to_le_bytes())?;
        append(&mut bytes, text.as_bytes())?;
    }
    append(&mut bytes, &root.page_size().bytes().to_le_bytes())?;
    append(&mut bytes, &root.local().encode()?)?;
    Ok(bytes)
}
fn take<'a>(bytes: &mut &'a [u8], length: usize) -> Result<&'a [u8], CatalogError> {
    let part = bytes.get(..length).ok_or(CatalogError::Encoding)?;
    *bytes = bytes.get(length..).ok_or(CatalogError::Encoding)?;
    Ok(part)
}
fn text<'a>(bytes: &mut &'a [u8]) -> Result<&'a str, CatalogError> {
    let length = u16::from_le_bytes(
        take(bytes, 2)?
            .try_into()
            .map_err(|_| CatalogError::Encoding)?,
    ) as usize;
    if length == 0 || length > 128 {
        return Err(CatalogError::Encoding);
    }
    std::str::from_utf8(take(bytes, length)?).map_err(|_| CatalogError::Encoding)
}
pub(crate) fn decode(mut bytes: &[u8]) -> Result<TreeRoot, CatalogError> {
    if take(&mut bytes, 4)? != b"ORCR" {
        return Err(CatalogError::Encoding);
    }
    if take(&mut bytes, 2)? != [1, 0] {
        return Err(CatalogError::Version);
    }
    let store = text(&mut bytes)?
        .parse()
        .map_err(|_| CatalogError::Encoding)?;
    let namespace = text(&mut bytes)?
        .parse()
        .map_err(|_| CatalogError::Encoding)?;
    let database = text(&mut bytes)?
        .parse()
        .map_err(|_| CatalogError::Encoding)?;
    let size = u64::from_le_bytes(
        take(&mut bytes, 8)?
            .try_into()
            .map_err(|_| CatalogError::Encoding)?,
    );
    let size = PageSizeCandidate::try_from(size).map_err(|_| CatalogError::Encoding)?;
    let local = LocalTreeRoot::decode(take(&mut bytes, 24)?)?;
    if !bytes.is_empty() {
        return Err(CatalogError::Encoding);
    }
    Ok(TreeRoot::new(
        store,
        DatabaseScope {
            namespace,
            database,
        },
        size,
        local,
    ))
}
impl CatalogRoots {
    pub fn lookup<R: PageReader + ?Sized>(
        reader: &TreeReader<'_, R>,
        root: &TreeRoot,
        key: &RootKey,
        cancel: &CancellationToken,
    ) -> Result<Option<TreeRoot>, CatalogError> {
        let Some(value) = reader.lookup_root(root, &key_bytes(key)?, cancel)? else {
            return Ok(None);
        };
        let LookupValue::Inline(bytes) = value else {
            return Err(CatalogError::Encoding);
        };
        let found = decode(&bytes)?;
        Self::new(root).check(&found)?;
        Ok(Some(found))
    }
    pub fn load<R: PageReader + ?Sized>(
        reader: &TreeReader<'_, R>,
        root: &TreeRoot,
        cancel: &CancellationToken,
    ) -> Result<Self, CatalogError> {
        let mut roots = Self::new(root);
        for entry in reader.range(root, TraversalLimits::default(), cancel.clone())? {
            let entry = entry?;
            let key = decode_key(&entry.key)?;
            let LeafValue::Inline(bytes) = entry.value.as_value() else {
                return Err(CatalogError::Encoding);
            };
            roots.set(key, decode(bytes)?)?;
        }
        Ok(roots)
    }
    pub fn freeze<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        base: &TreeRoot,
        owner: AllocationOwner,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<FrozenTree, CatalogError> {
        self.check(base)?;
        let previous = Self::load(reader, base, cancel)?;
        let mut removed = Vec::new();
        let mut changed = Vec::new();
        for (key, _) in previous.entries() {
            if self.get(key).is_none() {
                removed.try_reserve(1)?;
                removed.push(key_bytes(key)?);
            }
        }
        for (key, root) in self.entries() {
            if previous.get(key) != Some(root) {
                changed.try_reserve(1)?;
                changed.push((key_bytes(key)?, encode(root)?, previous.get(key).is_some()));
            }
        }
        let mut operations = Vec::new();
        operations.try_reserve_exact(removed.len() + changed.len())?;
        for key in &removed {
            operations.push(Mutation::Remove(key));
        }
        for (key, bytes, exists) in &changed {
            operations.push(if *exists {
                Mutation::Replace(key, LeafValue::Inline(bytes))
            } else {
                Mutation::Insert(key, LeafValue::Inline(bytes))
            });
        }
        let mut edit = reader.edit(base, owner, EditLimits::default(), cancel)?;
        edit.apply_batch(&operations, cancel)?;
        Ok(edit.freeze(allocator, cancel)?)
    }
}
