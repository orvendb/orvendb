use std::{fmt, ops::Bound};

use super::{MAX_KEY_BYTES, TreeError, private_leaf::copy_bytes, walk::Fence};

pub struct KeyRange {
    pub(crate) lower: Bound<Vec<u8>>,
    pub(crate) upper: Bound<Vec<u8>>,
}

impl KeyRange {
    pub(crate) fn buffer_bytes(&self) -> usize {
        [&self.lower, &self.upper]
            .into_iter()
            .map(|bound| match bound {
                Bound::Included(key) | Bound::Excluded(key) => key.capacity(),
                Bound::Unbounded => 0,
            })
            .sum()
    }
    pub fn prefix(prefix: &[u8]) -> Result<Self, TreeError> {
        if prefix.is_empty() {
            return Ok(Self::all());
        }
        let lower = Self::copy_key(prefix)?;
        let mut upper = Self::copy_key(prefix)?;
        let upper = if let Some(index) = upper.iter().rposition(|byte| *byte < u8::MAX) {
            *upper.get_mut(index).ok_or(TreeError::EntryIndex)? += 1;
            upper.truncate(index + 1);
            Bound::Excluded(upper)
        } else {
            Bound::Unbounded
        };
        Ok(Self {
            lower: Bound::Included(lower),
            upper,
        })
    }
    pub fn new(lower: Bound<&[u8]>, upper: Bound<&[u8]>) -> Result<Self, TreeError> {
        fn copy(bound: Bound<&[u8]>) -> Result<Bound<Vec<u8>>, TreeError> {
            match bound {
                Bound::Included(key) => Ok(Bound::Included(KeyRange::copy_key(key)?)),
                Bound::Excluded(key) => Ok(Bound::Excluded(KeyRange::copy_key(key)?)),
                Bound::Unbounded => Ok(Bound::Unbounded),
            }
        }
        Ok(Self {
            lower: copy(lower)?,
            upper: copy(upper)?,
        })
    }
    pub fn lower_bound(&self) -> Bound<&[u8]> {
        self.lower.as_ref().map(Vec::as_slice)
    }
    pub fn upper_bound(&self) -> Bound<&[u8]> {
        self.upper.as_ref().map(Vec::as_slice)
    }
    pub const fn all() -> Self {
        Self {
            lower: Bound::Unbounded,
            upper: Bound::Unbounded,
        }
    }
    pub fn inclusive(lower: Option<&[u8]>, upper: Option<&[u8]>) -> Result<Self, TreeError> {
        Ok(Self {
            lower: lower
                .map(Self::copy_key)
                .transpose()?
                .map_or(Bound::Unbounded, Bound::Included),
            upper: upper
                .map(Self::copy_key)
                .transpose()?
                .map_or(Bound::Unbounded, Bound::Included),
        })
    }
    pub(crate) fn copy_key(key: &[u8]) -> Result<Vec<u8>, TreeError> {
        if key.len() > MAX_KEY_BYTES {
            return Err(TreeError::InvalidKey);
        }
        copy_bytes(key)
    }
    pub fn is_empty(&self) -> bool {
        if matches!(&self.upper, Bound::Included(key) | Bound::Excluded(key) if key.is_empty()) {
            return true;
        }
        match (&self.lower, &self.upper) {
            (Bound::Included(lower), Bound::Included(upper)) => lower > upper,
            (
                Bound::Included(lower) | Bound::Excluded(lower),
                Bound::Included(upper) | Bound::Excluded(upper),
            ) => lower >= upper,
            _ => false,
        }
    }
    pub fn contains(&self, key: &[u8]) -> bool {
        !self.before(key) && !self.after(key)
    }
    pub(crate) fn before(&self, key: &[u8]) -> bool {
        match &self.lower {
            Bound::Unbounded => false,
            Bound::Included(lower) => key < lower.as_slice(),
            Bound::Excluded(lower) => key <= lower.as_slice(),
        }
    }
    pub(crate) fn after(&self, key: &[u8]) -> bool {
        match &self.upper {
            Bound::Unbounded => false,
            Bound::Included(upper) => key > upper.as_slice(),
            Bound::Excluded(upper) => key >= upper.as_slice(),
        }
    }
    pub(crate) fn intersects(&self, fence: &Fence) -> bool {
        if self.is_empty() {
            return false;
        }
        if let Some(upper) = &fence.upper {
            let lower = match &self.lower {
                Bound::Included(key) | Bound::Excluded(key) => Some(key),
                Bound::Unbounded => None,
            };
            if lower.is_some_and(|lower| upper <= lower) {
                return false;
            }
        }
        !fence.lower.as_ref().is_some_and(|lower| self.after(lower))
    }
    pub(crate) fn start(&self, descending: bool) -> Option<&[u8]> {
        match if descending { &self.upper } else { &self.lower } {
            Bound::Included(key) | Bound::Excluded(key) => Some(key),
            Bound::Unbounded => None,
        }
    }
}
impl fmt::Debug for KeyRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("KeyRange")
            .field("empty", &self.is_empty())
            .finish_non_exhaustive()
    }
}
