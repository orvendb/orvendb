use orven_core::cancellation::CancellationToken;

use super::{BranchError, BranchIdentity, BranchMetadata};

pub fn validate_ancestry(
    metadata: &BranchMetadata,
    maximum_ancestor_reads: usize,
    mut resolve: impl FnMut(&BranchIdentity) -> Result<Option<BranchMetadata>, BranchError>,
    cancel: &CancellationToken,
) -> Result<usize, BranchError> {
    if maximum_ancestor_reads == 0 || maximum_ancestor_reads > 65536 {
        return Err(BranchError::InvalidLimit);
    }
    cancel.check()?;
    let mut chain = Vec::new();
    chain.try_reserve(1)?;
    chain.push(metadata.clone());
    while let Some(parent) = chain
        .last()
        .ok_or(BranchError::InvalidParent)?
        .lineage()
        .parent()
    {
        cancel.check()?;
        if chain.iter().any(|entry| entry.identity() == parent) {
            return Err(BranchError::AncestryCycle);
        }
        if chain.len() > maximum_ancestor_reads {
            return Err(BranchError::AncestryLimit);
        }
        let ancestor = resolve(parent)?.ok_or(BranchError::MissingParent)?;
        if ancestor.identity() != parent
            || ancestor.identity().store_id() != metadata.identity().store_id()
            || ancestor.identity().database() != metadata.identity().database()
        {
            return Err(BranchError::InvalidParent);
        }
        chain.try_reserve(1)?;
        chain.push(ancestor);
    }
    for pair in chain.windows(2) {
        let [child, parent] = pair else {
            return Err(BranchError::InvalidParent);
        };
        if parent.creation_order() >= child.creation_order() {
            return Err(BranchError::InvalidParent);
        }
    }
    cancel.check()?;
    Ok(chain.len() - 1)
}
