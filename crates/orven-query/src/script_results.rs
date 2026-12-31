use crate::{BoundScript, ExecutionError, Span, StatementResult, StatementStatus};
use orven_tx::CommitReceipt;
use serde::Serialize;
#[derive(Clone, Serialize)]
pub struct ScriptDocumentOutcome {
    pub id: String,
    pub revision: String,
    pub status: StatementStatus,
    pub commit_sequence: Option<u64>,
}
impl StatementResult {
    pub(crate) fn prepare_output(
        &mut self,
        bound: &BoundScript<'_, '_>,
        span: Span,
    ) -> Result<(), ExecutionError> {
        let count = self.document.as_ref().map_or(0, |d| d.writes().len());
        let extra = match &self.catalog {
            Some(
                crate::StagedCatalogChange::SchemaDefined(s)
                | crate::StagedCatalogChange::SchemaAltered(s),
            ) => s.encode()?.len().saturating_mul(4).saturating_add(65536),
            Some(
                crate::StagedCatalogChange::IndexCreated(i)
                | crate::StagedCatalogChange::IndexRebuilt(i),
            ) => i.memory_bytes(),
            _ => 0,
        };
        bound
            .script
            .arena()
            .budget
            .charge(count.saturating_mul(2048).saturating_add(extra), span)?;
        self.documents.try_reserve_exact(count)?;
        if let Some(document) = &self.document {
            for write in document.writes() {
                self.documents.push(ScriptDocumentOutcome {
                    id: write.identity().record().as_str().to_owned(),
                    revision: write.staged_revision().to_string(),
                    status: StatementStatus::Staged,
                    commit_sequence: None,
                });
            }
        }
        self.affected = Some(if self.catalog.is_some() { 1 } else { count });
        Ok(())
    }
    pub(crate) fn mark(&mut self, status: StatementStatus) {
        self.status = status;
        for document in &mut self.documents {
            document.status = status;
        }
    }
    pub(crate) fn finalize(&mut self, receipt: &CommitReceipt) {
        self.receipt = Some(crate::script_session::ScriptCommitReceipt::from_native(
            receipt,
        ));
        self.transaction = Some(receipt.identity().id().as_str().into());
        self.status = if self.operation == crate::Operation::DocumentRead {
            StatementStatus::Read
        } else {
            StatementStatus::Committed
        };
        if let Some(change) = &self.document {
            for (outcome, pending) in self.documents.iter_mut().zip(change.writes()) {
                match pending.committed(receipt) {
                    Ok(revision) => {
                        outcome.status = StatementStatus::Committed;
                        outcome.commit_sequence = Some(revision.commit_sequence.get());
                    }
                    Err(orven_tx::TransactionError::Document(
                        orven_document::DocumentError::Conflict,
                    )) => outcome.status = StatementStatus::Superseded,
                    _ => outcome.status = StatementStatus::Unverified,
                }
            }
        }
        if !self.documents.is_empty()
            && self
                .documents
                .iter()
                .all(|d| d.status == StatementStatus::Superseded)
        {
            self.status = StatementStatus::Superseded;
        }
    }
}
