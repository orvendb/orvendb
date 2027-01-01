use crate::decision_authority::current_actor;
use crate::decision_storage::decision_root;
use crate::{DocumentSnapshot, TransactionError};
use orven_branch::BranchIdentity;
use orven_catalog::CatalogRoots;
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_decision::{
    DecisionAuthorizer, DecisionError, DecisionId, DecisionOperation, DecisionRequirement,
    DecisionStatus, DecisionSummary,
};
use orven_storage::tree::{KeyRange, TraversalLimits, TreeRoot};
use std::ops::Bound;
#[derive(Clone)]
pub struct DecisionCursor {
    root: TreeRoot,
    branch: BranchIdentity,
    status: Option<DecisionStatus>,
    after: Vec<u8>,
}
pub struct DecisionPage {
    pub entries: Vec<DecisionSummary>,
    pub next: Option<DecisionCursor>,
    pub examined: usize,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn list_decisions(
        &self,
        status: Option<DecisionStatus>,
        maximum: usize,
        cursor: Option<&DecisionCursor>,
        authority: &dyn DecisionAuthorizer,
        cancel: &CancellationToken,
    ) -> Result<DecisionPage, TransactionError> {
        if !(1..=128).contains(&maximum) {
            return Err(DecisionError::Limit.into());
        }
        let scope = crate::dependency_scope(self.branch())?;
        let actor = current_actor(authority)?;
        let requirement = DecisionRequirement {
            operation: DecisionOperation::List,
            scope: scope.clone(),
            decision: None,
            resource: None,
            capability: None,
        };
        if !authority.authorize(&actor, &requirement) {
            return Err(DecisionError::Denied.into());
        }
        if cursor.is_some_and(|c| {
            c.root != *self.root() || &c.branch != self.branch() || c.status != status
        }) {
            return Err(DecisionError::Scope.into());
        }
        let Some(root) =
            CatalogRoots::lookup(self.reader, self.root(), &decision_root("records")?, cancel)?
        else {
            return Ok(DecisionPage {
                entries: Vec::new(),
                next: None,
                examined: 0,
            });
        };
        let prefix = DecisionId::storage_prefix(&scope)?;
        let all = KeyRange::prefix(&prefix)?;
        let range = KeyRange::new(
            cursor.map_or(all.lower_bound(), |c| Bound::Excluded(c.after.as_slice())),
            all.upper_bound(),
        )?;
        let mut page = DecisionPage {
            entries: Vec::new(),
            next: None,
            examined: 0,
        };
        let mut after = None;
        let mut more = false;
        let mut checks = vec![requirement];
        let mut memory = 0usize;
        for entry in self
            .reader
            .range_bounded(&root, range, TraversalLimits::new(4096)?, cancel.clone())?
            .take(257)
        {
            let entry = entry?;
            if page.examined >= 256 || page.entries.len() >= maximum {
                more = true;
                break;
            }
            let name = std::str::from_utf8(
                entry
                    .key
                    .get(prefix.len()..)
                    .ok_or(DecisionError::Encoding)?,
            )
            .map_err(|_| DecisionError::Encoding)?;
            let id = DecisionId::new(scope.clone(), name)?;
            let read = DecisionRequirement {
                operation: DecisionOperation::Read,
                scope: scope.clone(),
                decision: Some(id.clone()),
                resource: None,
                capability: None,
            };
            if authority.authorize(&actor, &read) {
                let record = self
                    .decision(&id, authority, cancel)?
                    .ok_or(DecisionError::Encoding)?;
                if status.is_none_or(|s| record.status == s) {
                    let summary = record.summary();
                    let bytes = summary.outcome.as_ref().map_or(1024, |o| {
                        o.mutations.len().saturating_mul(512).saturating_add(1024)
                    });
                    if memory.saturating_add(bytes) > 8_388_608 {
                        more = true;
                        break;
                    }
                    memory = memory.saturating_add(bytes);
                    page.entries.push(summary);
                    checks.push(read);
                }
            }
            page.examined += 1;
            after = Some(entry.key);
        }
        if more {
            page.next = Some(DecisionCursor {
                root: self.root().clone(),
                branch: self.branch().clone(),
                status,
                after: after.ok_or(DecisionError::Limit)?,
            });
        }
        if authority.actor() != Some(actor.as_str())
            || checks.iter().any(|r| !authority.authorize(&actor, r))
        {
            return Err(DecisionError::Denied.into());
        }
        Ok(page)
    }
}
