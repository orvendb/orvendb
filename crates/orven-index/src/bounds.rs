use crate::{IndexDefinition, IndexError, component, prefix_successor};
use orven_core::value::DocumentValue;
use orven_storage::tree::KeyRange;
use std::ops::Bound;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IndexBounds {
    generation: Option<orven_core::Revision>,
    lower: Bound<Vec<u8>>,
    upper: Bound<Vec<u8>>,
}
impl IndexBounds {
    pub fn all() -> Self {
        Self {
            generation: None,
            lower: Bound::Unbounded,
            upper: Bound::Unbounded,
        }
    }
    pub fn prefix(
        definition: &IndexDefinition,
        values: &[Option<&DocumentValue>],
    ) -> Result<Self, IndexError> {
        let prefix = definition.prefix(values)?;
        if prefix.is_empty() {
            return Ok(Self::all());
        }
        let upper = prefix_successor(&prefix).map_or(Bound::Unbounded, Bound::Excluded);
        Ok(Self {
            generation: Some(definition.generation()?),
            lower: Bound::Included(prefix),
            upper,
        })
    }
    pub fn equality(
        definition: &IndexDefinition,
        values: &[Option<&DocumentValue>],
    ) -> Result<Self, IndexError> {
        if values.len() != definition.fields().len() {
            return Err(IndexError::Definition);
        }
        Self::prefix(definition, values)
    }
    pub fn range(
        definition: &IndexDefinition,
        prefix: &[Option<&DocumentValue>],
        lower: Bound<Option<&DocumentValue>>,
        upper: Bound<Option<&DocumentValue>>,
    ) -> Result<Self, IndexError> {
        let field = definition
            .fields()
            .get(prefix.len())
            .ok_or(IndexError::Definition)?;
        let base = definition.prefix(prefix)?;
        let prefix_bounds = Self::prefix(definition, prefix)?;
        let encode = |value| -> Result<Vec<u8>, IndexError> {
            let mut bytes = base.clone();
            bytes.extend(component(field, value)?);
            Ok(bytes)
        };
        let (lower, upper) = if field.direction == crate::Direction::Descending {
            (upper, lower)
        } else {
            (lower, upper)
        };
        let lower = match lower {
            Bound::Unbounded => prefix_bounds.lower,
            Bound::Included(value) => Bound::Included(encode(value)?),
            Bound::Excluded(value) => match prefix_successor(&encode(value)?) {
                Some(bytes) => Bound::Included(bytes),
                None => {
                    return Ok(Self {
                        generation: Some(definition.generation()?),
                        lower: Bound::Included(vec![0]),
                        upper: Bound::Excluded(vec![0]),
                    });
                }
            },
        };
        let upper = match upper {
            Bound::Unbounded => prefix_bounds.upper,
            Bound::Excluded(value) => Bound::Excluded(encode(value)?),
            Bound::Included(value) => {
                prefix_successor(&encode(value)?).map_or(Bound::Unbounded, Bound::Excluded)
            }
        };
        Ok(Self {
            generation: Some(definition.generation()?),
            lower,
            upper,
        })
    }
    pub fn check_generation(&self, definition: &IndexDefinition) -> Result<(), IndexError> {
        if let Some(generation) = self.generation
            && generation != definition.generation()?
        {
            return Err(IndexError::StaleGeneration);
        }
        Ok(())
    }
    pub fn key_range(&self) -> Result<KeyRange, IndexError> {
        Ok(KeyRange::new(
            self.lower.as_ref().map(Vec::as_slice),
            self.upper.as_ref().map(Vec::as_slice),
        )?)
    }
    pub fn after(&self, key: &[u8]) -> Result<KeyRange, IndexError> {
        if !self.key_range()?.contains(key) {
            return Err(IndexError::StaleCursor);
        }
        Ok(KeyRange::new(
            Bound::Excluded(key),
            self.upper.as_ref().map(Vec::as_slice),
        )?)
    }
    pub fn memory_bytes(&self) -> usize {
        [&self.lower, &self.upper]
            .into_iter()
            .map(|b| match b {
                Bound::Included(v) | Bound::Excluded(v) => v.capacity(),
                _ => 0,
            })
            .sum()
    }
}
