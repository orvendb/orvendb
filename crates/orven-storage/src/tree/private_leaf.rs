use std::fmt;

use super::{
    LeafEntry, LeafNode, LeafSearch, LeafValue, OVERFLOW_DESCRIPTOR_BYTES, OverflowDescriptor,
    TreeError, leaf::validate_key,
};
use crate::{PAGE_HEADER_BYTES, PageSizeCandidate};

const HEADER_BYTES: usize = 16;
const SLOT_BYTES: usize = 16;

pub enum OwnedLeafValue {
    Inline(Vec<u8>),
    Overflow(OverflowDescriptor),
}

impl OwnedLeafValue {
    pub fn as_value(&self) -> LeafValue<'_> {
        match self {
            Self::Inline(bytes) => LeafValue::Inline(bytes),
            Self::Overflow(descriptor) => LeafValue::Overflow(*descriptor),
        }
    }
    pub(crate) fn copy(value: LeafValue<'_>) -> Result<Self, TreeError> {
        match value {
            LeafValue::Inline(bytes) => Ok(Self::Inline(copy_bytes(bytes)?)),
            LeafValue::Overflow(descriptor) => Ok(Self::Overflow(descriptor)),
        }
    }
}

impl fmt::Debug for OwnedLeafValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inline(bytes) => formatter
                .debug_struct("InlineLeafValue")
                .field("length", &bytes.len())
                .finish_non_exhaustive(),
            Self::Overflow(descriptor) => formatter
                .debug_tuple("OverflowLeafValue")
                .field(descriptor)
                .finish(),
        }
    }
}

struct OwnedEntry {
    key: Vec<u8>,
    value: OwnedLeafValue,
}

impl OwnedEntry {
    fn as_entry(&self) -> LeafEntry<'_> {
        LeafEntry {
            key: &self.key,
            value: self.value.as_value(),
        }
    }
}

pub struct PrivateLeaf {
    entries: Vec<OwnedEntry>,
    page_size: PageSizeCandidate,
    payload_bytes: usize,
}

pub struct LeafSplit {
    pages: Vec<PrivateLeaf>,
}

impl LeafSplit {
    pub(crate) fn into_pages(self) -> Vec<PrivateLeaf> {
        self.pages
    }
    pub fn pages(&self) -> &[PrivateLeaf] {
        &self.pages
    }
    pub fn separator_key(&self, index: usize) -> Result<&[u8], TreeError> {
        self.pages
            .get(index.checked_add(1).ok_or(TreeError::EntryIndex)?)
            .ok_or(TreeError::EntryIndex)?
            .entry(0)
            .map(|entry| entry.key)
    }
}

pub(crate) fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, TreeError> {
    let mut copied = Vec::new();
    copied.try_reserve_exact(bytes.len())?;
    copied.extend_from_slice(bytes);
    Ok(copied)
}

fn value_length(value: LeafValue<'_>) -> usize {
    match value {
        LeafValue::Inline(bytes) => bytes.len(),
        LeafValue::Overflow(_) => OVERFLOW_DESCRIPTOR_BYTES,
    }
}

fn entry_weight(
    key: &[u8],
    value: LeafValue<'_>,
    page_size: PageSizeCandidate,
) -> Result<usize, TreeError> {
    validate_key(key)?;
    if let LeafValue::Overflow(descriptor) = value {
        descriptor.check_page_size(page_size)?;
    }
    SLOT_BYTES
        .checked_add(key.len())
        .and_then(|size| size.checked_add(value_length(value)))
        .filter(|size| *size <= page_size.bytes() as usize - PAGE_HEADER_BYTES - HEADER_BYTES)
        .ok_or(TreeError::PageFull)
}

impl PrivateLeaf {
    pub fn merge(&self, right: &Self) -> Result<Self, TreeError> {
        Self::from_entries(&self.combined(right)?, self.page_size)
    }

    fn combined<'a>(&'a self, right: &'a Self) -> Result<Vec<LeafEntry<'a>>, TreeError> {
        if self.page_size != right.page_size {
            return Err(TreeError::GeometryMismatch);
        }
        if let (Some(left), Some(right)) = (self.entries.last(), right.entries.first())
            && left.key >= right.key
        {
            return Err(TreeError::KeyOrder);
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.entries.len() + right.entries.len())?;
        entries.extend(
            self.entries
                .iter()
                .chain(&right.entries)
                .map(OwnedEntry::as_entry),
        );
        Ok(entries)
    }

    fn from_entries(
        entries: &[LeafEntry<'_>],
        page_size: PageSizeCandidate,
    ) -> Result<Self, TreeError> {
        let mut leaf = Self::new(page_size);
        for entry in entries {
            leaf.insert(entry.key, entry.value)?;
        }
        Ok(leaf)
    }

    pub fn redistribute(&self, right: &Self) -> Result<LeafSplit, TreeError> {
        let entries = self.combined(right)?;
        let total = self.payload_bytes + right.payload_bytes - 2 * HEADER_BYTES;
        let budget = self.page_size.bytes() as usize - PAGE_HEADER_BYTES - HEADER_BYTES;
        let mut prefix = 0usize;
        let mut best = None;
        for cut in 1..entries.len() {
            let entry = entries.get(cut - 1).ok_or(TreeError::EntryIndex)?;
            prefix += entry_weight(entry.key, entry.value, self.page_size)?;
            let suffix = total - prefix;
            if prefix <= budget
                && suffix <= budget
                && best.is_none_or(|(_, difference)| prefix.abs_diff(suffix) < difference)
            {
                best = Some((cut, prefix.abs_diff(suffix)));
            }
        }
        let (cut, _) = best.ok_or(TreeError::RebalanceImpossible)?;
        let mut pages = Vec::new();
        pages.try_reserve_exact(2)?;
        pages.push(Self::from_entries(
            entries.get(..cut).ok_or(TreeError::EntryIndex)?,
            self.page_size,
        )?);
        pages.push(Self::from_entries(
            entries.get(cut..).ok_or(TreeError::EntryIndex)?,
            self.page_size,
        )?);
        Ok(LeafSplit { pages })
    }

    pub fn split_insert(&self, key: &[u8], value: LeafValue<'_>) -> Result<LeafSplit, TreeError> {
        let index = match self.search(key)? {
            LeafSearch::Found(_) => return Err(TreeError::DuplicateKey),
            LeafSearch::InsertAt(index) => index,
        };
        let weight = entry_weight(key, value, self.page_size)?;
        if self
            .payload_bytes
            .checked_add(weight)
            .is_some_and(|size| size <= self.page_size.bytes() as usize - PAGE_HEADER_BYTES)
        {
            return Err(TreeError::SplitNotRequired);
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.entries.len() + 1)?;
        entries.extend(self.entries.iter().map(OwnedEntry::as_entry));
        entries.insert(index, LeafEntry { key, value });
        let budget = self.page_size.bytes() as usize - PAGE_HEADER_BYTES - HEADER_BYTES;
        let mut total = 0usize;
        for entry in &entries {
            total = total
                .checked_add(entry_weight(entry.key, entry.value, self.page_size)?)
                .ok_or(TreeError::PageFull)?;
        }
        let mut prefix = 0usize;
        let mut best: Option<(usize, usize)> = None;
        for cut in 1..entries.len() {
            let entry = entries.get(cut - 1).ok_or(TreeError::EntryIndex)?;
            prefix += entry_weight(entry.key, entry.value, self.page_size)?;
            let suffix = total - prefix;
            if prefix <= budget
                && suffix <= budget
                && best.is_none_or(|(_, difference)| prefix.abs_diff(suffix) < difference)
            {
                best = Some((cut, prefix.abs_diff(suffix)));
            }
        }
        let mut boundaries = Vec::new();
        boundaries.try_reserve_exact(3)?;
        if let Some((cut, _)) = best {
            boundaries.push(cut);
            boundaries.push(entries.len());
        } else {
            let mut used = 0;
            for (index, entry) in entries.iter().enumerate() {
                let weight = entry_weight(entry.key, entry.value, self.page_size)?;
                if used + weight > budget {
                    boundaries.push(index);
                    used = 0;
                }
                used += weight;
            }
            boundaries.push(entries.len());
        }
        if !(2..=3).contains(&boundaries.len()) {
            return Err(TreeError::RebalanceImpossible);
        }
        let mut pages = Vec::new();
        pages.try_reserve_exact(boundaries.len())?;
        let mut start = 0;
        for end in boundaries {
            let mut page = Self::new(self.page_size);
            for entry in entries.get(start..end).ok_or(TreeError::EntryIndex)? {
                page.insert(entry.key, entry.value)?;
            }
            pages.push(page);
            start = end;
        }
        Ok(LeafSplit { pages })
    }

    pub fn new(page_size: PageSizeCandidate) -> Self {
        Self {
            entries: Vec::new(),
            page_size,
            payload_bytes: HEADER_BYTES,
        }
    }

    pub fn from_node(node: &LeafNode<'_>, page_size: PageSizeCandidate) -> Result<Self, TreeError> {
        let mut leaf = Self::new(page_size);
        for index in 0..node.entry_count() {
            let entry = node.entry(index)?;
            leaf.insert(entry.key, entry.value)?;
        }
        Ok(leaf)
    }

    pub fn page_size(&self) -> PageSizeCandidate {
        self.page_size
    }
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }
    pub fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }

    pub fn entry(&self, index: usize) -> Result<LeafEntry<'_>, TreeError> {
        self.entries
            .get(index)
            .map(OwnedEntry::as_entry)
            .ok_or(TreeError::EntryIndex)
    }

    pub fn search(&self, key: &[u8]) -> Result<LeafSearch, TreeError> {
        validate_key(key)?;
        Ok(
            match self
                .entries
                .binary_search_by(|entry| entry.key.as_slice().cmp(key))
            {
                Ok(index) => LeafSearch::Found(index),
                Err(index) => LeafSearch::InsertAt(index),
            },
        )
    }

    pub fn insert(&mut self, key: &[u8], value: LeafValue<'_>) -> Result<(), TreeError> {
        let index = match self.search(key)? {
            LeafSearch::Found(_) => return Err(TreeError::DuplicateKey),
            LeafSearch::InsertAt(index) => index,
        };
        let weight = entry_weight(key, value, self.page_size)?;
        let payload_bytes = self
            .payload_bytes
            .checked_add(weight)
            .filter(|size| *size <= self.page_size.bytes() as usize - PAGE_HEADER_BYTES)
            .ok_or(TreeError::PageFull)?;
        let entry = OwnedEntry {
            key: copy_bytes(key)?,
            value: OwnedLeafValue::copy(value)?,
        };
        self.entries.try_reserve(1)?;
        self.entries.insert(index, entry);
        self.payload_bytes = payload_bytes;
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, TreeError> {
        let mut entries = Vec::new();
        entries.try_reserve_exact(self.entries.len())?;
        entries.extend(self.entries.iter().map(OwnedEntry::as_entry));
        LeafNode::encode(&entries, self.page_size)
    }

    pub fn replace(
        &mut self,
        key: &[u8],
        value: LeafValue<'_>,
    ) -> Result<OwnedLeafValue, TreeError> {
        let index = match self.search(key)? {
            LeafSearch::Found(index) => index,
            LeafSearch::InsertAt(_) => return Err(TreeError::KeyNotFound),
        };
        entry_weight(key, value, self.page_size)?;
        let old = self.entries.get(index).ok_or(TreeError::EntryIndex)?;
        let payload_bytes = self
            .payload_bytes
            .checked_sub(value_length(old.value.as_value()))
            .and_then(|size| size.checked_add(value_length(value)))
            .filter(|size| *size <= self.page_size.bytes() as usize - PAGE_HEADER_BYTES)
            .ok_or(TreeError::PageFull)?;
        let replacement = OwnedLeafValue::copy(value)?;
        let entry = self.entries.get_mut(index).ok_or(TreeError::EntryIndex)?;
        let previous = std::mem::replace(&mut entry.value, replacement);
        self.payload_bytes = payload_bytes;
        Ok(previous)
    }

    pub fn remove(&mut self, key: &[u8]) -> Result<OwnedLeafValue, TreeError> {
        let index = match self.search(key)? {
            LeafSearch::Found(index) => index,
            LeafSearch::InsertAt(_) => return Err(TreeError::KeyNotFound),
        };
        let entry = self.entries.get(index).ok_or(TreeError::EntryIndex)?;
        let weight = entry_weight(&entry.key, entry.value.as_value(), self.page_size)?;
        let payload_bytes = self
            .payload_bytes
            .checked_sub(weight)
            .filter(|size| *size >= HEADER_BYTES)
            .ok_or(TreeError::MalformedLeaf)?;
        let removed = self.entries.remove(index);
        self.payload_bytes = payload_bytes;
        Ok(removed.value)
    }
}

impl fmt::Debug for PrivateLeaf {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateLeaf")
            .field("entries", &self.entries.len())
            .field("payload_bytes", &self.payload_bytes)
            .finish_non_exhaustive()
    }
}
