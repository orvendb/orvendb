use crate::{BranchCatalog, BranchError, BranchIdentity, CatalogSnapshot};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    fn ancestry_snapshots(
        &self,
        branch: &BranchIdentity,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<CatalogSnapshot>, BranchError> {
        let entry = self
            .read_entry(branch, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let mut next =
            match self.history_revision(branch, entry.metadata().head().revision(), cancel)? {
                Some(history) if !history.expired => Some(history.snapshot),
                _ => entry
                    .metadata()
                    .lineage()
                    .base()
                    .map(|r| self.read_snapshot(r, cancel))
                    .transpose()?
                    .flatten(),
            };
        let mut points = Vec::new();
        while let Some(snapshot) = next {
            cancel.check()?;
            if points.len() >= maximum {
                return Err(BranchError::AncestryLimit);
            }
            if points
                .iter()
                .any(|p: &CatalogSnapshot| p.reference() == snapshot.reference())
            {
                return Err(BranchError::AncestryCycle);
            }
            let parent = match self.history_revision(
                snapshot.source_branch(),
                snapshot.reference().revision,
                cancel,
            )? {
                Some(history) if history.snapshot.root() == snapshot.root() => history.parent,
                Some(_) => return Err(BranchError::InvalidEncoding),
                None => self
                    .read_entry(snapshot.source_branch(), cancel)?
                    .ok_or(BranchError::MissingParent)?
                    .metadata()
                    .lineage()
                    .base()
                    .cloned(),
            };
            next = parent
                .filter(|r| r != snapshot.reference())
                .map(|r| self.read_snapshot(&r, cancel))
                .transpose()?
                .flatten();
            points.push(snapshot);
        }
        Ok(points)
    }
    pub fn common_ancestor(
        &self,
        source: &BranchIdentity,
        destination: &BranchIdentity,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<CatalogSnapshot>, BranchError> {
        if !(1..=4096).contains(&maximum) {
            return Err(BranchError::InvalidLimit);
        }
        crate::catalog::check_identity(self.root(), source)?;
        crate::catalog::check_identity(self.root(), destination)?;
        let source = self.ancestry_snapshots(source, maximum, cancel)?;
        let destination = self.ancestry_snapshots(destination, maximum, cancel)?;
        let mut best: Option<(usize, CatalogSnapshot)> = None;
        for (a, left) in source.iter().enumerate() {
            for (b, right) in destination.iter().enumerate() {
                cancel.check()?;
                if left.root() == right.root()
                    && left.reference().revision == right.reference().revision
                    && best.as_ref().is_none_or(|(rank, _)| a + b < *rank)
                {
                    best = Some((a + b, left.clone()));
                }
            }
        }
        Ok(best.map(|(_, snapshot)| snapshot))
    }
}
