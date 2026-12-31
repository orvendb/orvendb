use std::fmt;
use std::sync::Arc;

use orven_core::cancellation::CancellationToken;
use orven_core::identifier::StoreId;
use orven_core::page::{PageAddress, PageId, PageReader};
use orven_core::scope::DatabaseScope;
use orven_core::{Error, ErrorKind};

use super::{
    InternalNode, InternalRoute, LeafNode, LeafSearch, LeafValue, LocalTreeRoot, MAX_TREE_HEIGHT,
    TreeError, leaf::validate_key,
};
use crate::{PageReadBuffer, PageSizeCandidate, PageType, VerifiedReadOnlyStorage};

pub struct VerifiedTreePages<'a> {
    storage: &'a VerifiedReadOnlyStorage,
    database: DatabaseScope,
}

impl<'a> VerifiedTreePages<'a> {
    pub fn new(storage: &'a VerifiedReadOnlyStorage, database: DatabaseScope) -> Self {
        Self { storage, database }
    }
}

impl PageReader for VerifiedTreePages<'_> {
    fn read_page(
        &self,
        address: &PageAddress,
        cancellation: &CancellationToken,
    ) -> orven_core::Result<Arc<[u8]>> {
        cancellation.check()?;
        if &address.store != self.storage.manifest().store_id() || address.database != self.database
        {
            return Err(Error::new(ErrorKind::PermissionDenied));
        }
        let page = self
            .storage
            .read_cached(address.page)
            .map_err(Error::from)?;
        cancellation.check()?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(page.bytes().len())
            .map_err(|error| Error::with_source(ErrorKind::ResourceExhausted, error))?;
        bytes.extend_from_slice(page.bytes());
        Ok(Arc::from(bytes.into_boxed_slice()))
    }
}

pub struct TreeReader<'a, R: PageReader + ?Sized> {
    read_requests: std::sync::atomic::AtomicU64,
    read_bytes: std::sync::atomic::AtomicU64,
    pub(crate) source: &'a R,
    pub(crate) store: StoreId,
    pub(crate) database: DatabaseScope,
    pub(crate) page_size: PageSizeCandidate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LookupLimits {
    maximum_height: u8,
    maximum_page_reads: u32,
}

impl LookupLimits {
    pub fn new(maximum_height: u8, maximum_page_reads: u32) -> Result<Self, TreeError> {
        if !(1..=MAX_TREE_HEIGHT).contains(&maximum_height)
            || maximum_page_reads == 0
            || maximum_page_reads > u32::from(MAX_TREE_HEIGHT)
        {
            return Err(TreeError::InvalidLimits);
        }
        Ok(Self {
            maximum_height,
            maximum_page_reads,
        })
    }
}

impl Default for LookupLimits {
    fn default() -> Self {
        Self {
            maximum_height: MAX_TREE_HEIGHT,
            maximum_page_reads: u32::from(MAX_TREE_HEIGHT),
        }
    }
}

pub enum LookupValue {
    Inline(Box<[u8]>),
    Overflow(super::OverflowDescriptor),
}

impl fmt::Debug for LookupValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow(descriptor) => formatter
                .debug_tuple("OverflowTreeValue")
                .field(descriptor)
                .finish(),
            Self::Inline(bytes) => formatter
                .debug_struct("InlineTreeValue")
                .field("length", &bytes.len())
                .finish_non_exhaustive(),
        }
    }
}

#[derive(Default)]
struct KeyFence {
    lower: Option<Vec<u8>>,
    upper: Option<Vec<u8>>,
}

impl KeyFence {
    fn check(&self, first: &[u8], last: &[u8]) -> Result<(), TreeError> {
        if self
            .lower
            .as_ref()
            .is_some_and(|lower| first < lower.as_slice())
            || self
                .upper
                .as_ref()
                .is_some_and(|upper| last >= upper.as_slice())
        {
            return Err(TreeError::KeyRange);
        }
        Ok(())
    }

    fn narrow(&mut self, route: &InternalRoute<'_>) -> Result<(), TreeError> {
        if let Some(lower) = route.lower_inclusive {
            self.lower = Some(copy_bytes(lower)?);
        }
        if let Some(upper) = route.upper_exclusive {
            self.upper = Some(copy_bytes(upper)?);
        }
        if let (Some(lower), Some(upper)) = (&self.lower, &self.upper)
            && lower >= upper
        {
            return Err(TreeError::KeyRange);
        }
        Ok(())
    }
}

fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, TreeError> {
    let mut copied = Vec::new();
    copied.try_reserve_exact(bytes.len())?;
    copied.extend_from_slice(bytes);
    Ok(copied)
}

impl<'a, R: PageReader + ?Sized> TreeReader<'a, R> {
    pub(crate) fn page_size(&self) -> PageSizeCandidate {
        self.page_size
    }

    pub fn new(
        source: &'a R,
        store: StoreId,
        database: DatabaseScope,
        page_size: PageSizeCandidate,
    ) -> Self {
        Self {
            source,
            read_requests: std::sync::atomic::AtomicU64::new(0),
            read_bytes: std::sync::atomic::AtomicU64::new(0),
            store,
            database,
            page_size,
        }
    }

    pub fn lookup(
        &self,
        root: LocalTreeRoot,
        key: &[u8],
        cancellation: &CancellationToken,
    ) -> Result<Option<LookupValue>, TreeError> {
        self.lookup_with_limits(root, key, LookupLimits::default(), cancellation)
    }

    pub fn fork_reader(&self) -> TreeReader<'a, R> {
        TreeReader::new(
            self.source,
            self.store.clone(),
            self.database.clone(),
            self.page_size,
        )
    }
    pub fn page_bytes_returned(&self) -> u64 {
        self.read_bytes.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn page_read_requests(&self) -> u64 {
        self.read_requests
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn lookup_with_limits(
        &self,
        root: LocalTreeRoot,
        key: &[u8],
        limits: LookupLimits,
        cancellation: &CancellationToken,
    ) -> Result<Option<LookupValue>, TreeError> {
        validate_key(key)?;
        cancellation.check()?;
        let Some(mut id) = root.page_id() else {
            return Ok(None);
        };
        let mut height = root.height();
        if height > limits.maximum_height {
            return Err(TreeError::DepthLimit);
        }
        let mut fence = KeyFence::default();
        let mut visited = [None; MAX_TREE_HEIGHT as usize];
        for read_index in 0..limits.maximum_page_reads {
            if visited
                .iter()
                .flatten()
                .any(|previous: &PageId| previous.slot == id.slot)
            {
                return Err(TreeError::AtPage {
                    page: id,
                    source: Box::new(TreeError::Cycle),
                });
            }
            *visited
                .get_mut(read_index as usize)
                .ok_or(TreeError::DepthLimit)? = Some(id);
            let page = self.read_frame(id, cancellation)?;
            let operation = (|| {
                if height == 1 {
                    if page.header().page_type()? != PageType::Leaf {
                        return Err(TreeError::NodeType);
                    }
                    let leaf = LeafNode::decode(page.payload())?;
                    if leaf.entry_count() == 0 {
                        return Err(TreeError::MalformedLeaf);
                    }
                    fence.check(leaf.entry(0)?.key, leaf.entry(leaf.entry_count() - 1)?.key)?;
                    return match leaf.search(key)? {
                        LeafSearch::InsertAt(_) => Ok(LookupStep::Value(None)),
                        LeafSearch::Found(index) => match leaf.entry(index)?.value {
                            LeafValue::Overflow(descriptor) => {
                                descriptor.check_page_size(self.page_size)?;
                                Ok(LookupStep::Value(Some(LookupValue::Overflow(descriptor))))
                            }
                            LeafValue::Inline(bytes) => Ok(LookupStep::Value(Some(
                                LookupValue::Inline(copy_bytes(bytes)?.into_boxed_slice()),
                            ))),
                        },
                    };
                }
                if page.header().page_type()? != PageType::Internal {
                    return Err(TreeError::NodeType);
                }
                let node = InternalNode::decode(page.payload())?;
                if node.height() != height {
                    return Err(TreeError::HeightMismatch);
                }
                fence.check(
                    node.separator(0)?.key,
                    node.separator(node.separator_count() - 1)?.key,
                )?;
                let route = node.route(key)?;
                fence.narrow(&route)?;
                Ok(LookupStep::Child(route.child))
            })()
            .map_err(|source| TreeError::AtPage {
                page: id,
                source: Box::new(source),
            })?;
            match operation {
                LookupStep::Value(value) => {
                    cancellation.check()?;
                    return Ok(value);
                }
                LookupStep::Child(child) => {
                    id = child;
                    height = height.checked_sub(1).ok_or(TreeError::HeightMismatch)?;
                }
            }
        }
        Err(TreeError::DepthLimit)
    }

    pub(crate) fn read_frame(
        &self,
        id: PageId,
        cancellation: &CancellationToken,
    ) -> Result<PageReadBuffer, TreeError> {
        cancellation.check()?;
        crate::encode_page_id(id)?;
        let address = PageAddress {
            store: self.store.clone(),
            database: self.database.clone(),
            page: id,
        };
        let _ = self.read_requests.fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |count| Some(count.saturating_add(1)),
        );
        let bytes = self
            .source
            .read_page(&address, cancellation)
            .map_err(|source| TreeError::Read { page: id, source })?;
        let _ = self.read_bytes.fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |n| Some(n.saturating_add(bytes.len() as u64)),
        );
        cancellation.check()?;
        if bytes.len() as u64 != self.page_size.bytes() {
            return Err(TreeError::AtPage {
                page: id,
                source: Box::new(TreeError::Page(crate::PageError::InvalidPageLength)),
            });
        }
        PageReadBuffer::decode(copy_bytes(&bytes)?, self.page_size, id).map_err(TreeError::Decode)
    }
}

enum LookupStep {
    Value(Option<LookupValue>),
    Child(PageId),
}
