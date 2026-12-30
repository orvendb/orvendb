use crate::{Transaction, TransactionError};
use orven_catalog::{RootKey, RootKind};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::{StoredDocument, ValueLimits};
use orven_index::{IndexDefinition, IndexError};

pub(crate) fn index_value_limits() -> ValueLimits {
    ValueLimits {
        maximum_bytes: 16_777_216,
        maximum_string_bytes: 16_777_216,
        maximum_binary_bytes: 16_777_216,
        maximum_working_bytes: 67_108_864,
        maximum_fields: 4096,
        ..ValueLimits::default()
    }
}
struct Transition {
    root: RootKey,
    old: Option<Vec<u8>>,
    new: Option<Vec<u8>>,
    record: RecordId,
    unique: bool,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn maintain_indexes(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let mut positions = Vec::new();
        positions.try_reserve_exact(self.writes.len())?;
        positions.extend(
            self.writes
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.root_key().kind() == RootKind::Collection)
                .map(|(index, _)| index),
        );
        let mut transitions = Vec::new();
        let mut scratch = positions.capacity() * size_of::<usize>();
        for position in positions {
            cancel.check()?;
            let entry = self
                .writes
                .get(position)
                .ok_or(TransactionError::Poisoned)?;
            let Ok(collection) = entry.root_key().name().parse::<CollectionId>() else {
                continue;
            };
            if self.identity().branch().database() == &orven_catalog::directory_scope()?
                || self.collection_metadata(&collection, cancel)?.is_none()
            {
                continue;
            }
            let definitions = self.indexes(&collection, cancel)?;
            if definitions.is_empty() {
                continue;
            }
            let entry = self
                .writes
                .get(position)
                .ok_or(TransactionError::Poisoned)?;
            let id: RecordId = std::str::from_utf8(entry.key())
                .map_err(|_| IndexError::Encoding)?
                .parse()
                .map_err(|_| IndexError::Encoding)?;
            let key = entry.root_key().clone();
            let after = entry
                .after()
                .map(|bytes| StoredDocument::decode(bytes, index_value_limits()))
                .transpose()?;
            let before = crate::document_snapshot::snapshot_bytes(
                self.reader,
                self.snapshot_root(),
                &key,
                id.as_str().as_bytes(),
                16_778_240,
                cancel,
            )?
            .map(|bytes| StoredDocument::decode(&bytes, index_value_limits()))
            .transpose()?;
            for document in [&before, &after].into_iter().flatten() {
                if document.identity().store() != self.snapshot_root().store_id()
                    || document.identity().database() != self.identity().branch().database()
                    || document.identity().collection() != &collection
                    || document.identity().record() != &id
                {
                    return Err(TransactionError::ScopeMismatch);
                }
            }
            let document_bytes = [&before, &after]
                .into_iter()
                .flatten()
                .filter_map(StoredDocument::body)
                .map(|body| body.footprint().estimated_memory_bytes)
                .sum::<usize>();
            let definition_bytes = definitions.iter().try_fold(
                0usize,
                |bytes, definition| -> Result<_, TransactionError> {
                    Ok(bytes.saturating_add(definition.encode()?.len()))
                },
            )?;
            if self
                .tracked_bytes()
                .saturating_add(scratch)
                .saturating_add(document_bytes)
                .saturating_add(definition_bytes)
                > self.limits.maximum_bytes()
            {
                return Err(TransactionError::Limit);
            }
            for definition in definitions {
                let old = derived_key(&definition, before.as_ref(), &id)?;
                let new = derived_key(&definition, after.as_ref(), &id)?;
                if old == new {
                    continue;
                }
                let root = definition.root_key()?;
                scratch = scratch.saturating_add(
                    size_of::<Transition>()
                        + root.name().len()
                        + id.as_str().len()
                        + old.as_ref().map_or(0, Vec::len)
                        + new.as_ref().map_or(0, Vec::len),
                );
                if self.tracked_bytes().saturating_add(scratch) > self.limits.maximum_bytes()
                    || transitions.len() >= self.limits.maximum_keys()
                {
                    return Err(TransactionError::Limit);
                }
                transitions.try_reserve(1)?;
                transitions.push(Transition {
                    root,
                    old,
                    new,
                    record: id.clone(),
                    unique: definition.unique(),
                });
            }
        }
        for transition in &transitions {
            if let Some(old) = &transition.old {
                let existing = self
                    .read_bytes(&transition.root, old, 256, cancel)?
                    .ok_or(IndexError::Mismatch)?;
                if existing != transition.record.as_str().as_bytes() {
                    return Err(IndexError::Mismatch.into());
                }
                self.stage_internal(&transition.root, old, None, cancel)?;
                if self.tracked_bytes().saturating_add(scratch) > self.limits.maximum_bytes() {
                    return Err(TransactionError::Limit);
                }
            }
        }
        for transition in &transitions {
            if let Some(new) = &transition.new {
                if let Some(existing) = self.read_bytes(&transition.root, new, 256, cancel)? {
                    if transition.unique && existing != transition.record.as_str().as_bytes() {
                        return Err(IndexError::Unique.into());
                    }
                    if !transition.unique {
                        return Err(IndexError::Mismatch.into());
                    }
                }
                self.stage_internal(
                    &transition.root,
                    new,
                    Some(transition.record.as_str().as_bytes()),
                    cancel,
                )?;
                if self.tracked_bytes().saturating_add(scratch) > self.limits.maximum_bytes() {
                    return Err(TransactionError::Limit);
                }
            }
        }
        Ok(())
    }
}
fn derived_key(
    definition: &IndexDefinition,
    document: Option<&StoredDocument>,
    id: &RecordId,
) -> Result<Option<Vec<u8>>, IndexError> {
    document
        .map(|d| definition.values_key(d))
        .transpose()?
        .flatten()
        .map(|key| definition.entry_key(&key, id))
        .transpose()
}
