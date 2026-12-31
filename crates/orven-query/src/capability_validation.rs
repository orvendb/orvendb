use crate::{BoundScript, ErrorCode, ExecutionError, LanguageError, ParsedOperation as P};
use orven_core::{ErrorKind, cancellation::CancellationToken};
use serde::Serialize;
#[derive(Serialize)]
pub struct ExecutionCapability {
    pub statement: usize,
    pub operation: &'static str,
    pub syntax_supported: bool,
    pub native_execution: bool,
    pub requires: Option<&'static str>,
}
impl BoundScript<'_, '_> {
    pub fn execution_capabilities(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<ExecutionCapability>, ExecutionError> {
        let mut results = Vec::new();
        results.try_reserve_exact(self.script.statements().len())?;
        for (index, statement) in self.script.statements().iter().enumerate() {
            crate::lexer::check_cancel(cancel, statement.span().start())?;
            if let Some(declaration) = statement.body().schema() {
                self.schema_definition(declaration, cancel)?;
            }
            let mut requirement = None;
            let mut anchor = None;
            match statement.parsed() {
                P::DocumentRead(read) => {
                    anchor = Some(read.filter);
                    if read.cursor.is_some() || self.pagination(index + 1)?.offset != 0 {
                        requirement = Some("phase_09_query_execution");
                    }
                }
                P::DocumentExplain(_) => requirement = Some("phase_09_physical_plans"),
                P::DocumentUpdate(update) => {
                    anchor = Some(update.selection.predicate);
                    let cardinality = self.mutation_cardinality(&update.selection)?;
                    if cardinality.maximum_matches != 1 || cardinality.selects_all {
                        requirement = Some("phase_09_bounded_selection");
                    }
                    for path in &update.unset {
                        if self
                            .script
                            .arena()
                            .field_path(*path)?
                            .segments()
                            .iter()
                            .any(|s| matches!(s, crate::PathSegment::Index(_)))
                        {
                            requirement = Some("array_unset_semantics");
                        }
                    }
                }
                P::DocumentDelete(delete) => {
                    anchor = Some(delete.selection.predicate);
                    let cardinality = self.mutation_cardinality(&delete.selection)?;
                    if cardinality.maximum_matches != 1 || cardinality.selects_all {
                        requirement = Some("phase_09_bounded_selection");
                    }
                }
                _ => {}
            }
            if requirement.is_none()
                && let Some(filter) = anchor
            {
                match self.point_id(filter) {
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::Unsupported => {
                        requirement = Some("phase_09_query_execution")
                    }
                    Err(error) => return Err(error),
                }
            }
            results.push(ExecutionCapability {
                statement: index + 1,
                operation: statement.operation().spelling(),
                syntax_supported: true,
                native_execution: requirement.is_none(),
                requires: requirement,
            });
        }
        Ok(results)
    }
    pub fn validate_execution(&self, cancel: &CancellationToken) -> Result<(), ExecutionError> {
        for capability in self.execution_capabilities(cancel)? {
            if !capability.native_execution {
                let statement = self
                    .script
                    .statements()
                    .get(capability.statement - 1)
                    .ok_or_else(|| crate::execution_error::failure(ErrorCode::InvalidArgument))?;
                return Err(
                    LanguageError::new(ErrorCode::ExecutionUnsupported, statement.span())
                        .in_statement(capability.statement)
                        .into(),
                );
            }
        }
        Ok(())
    }
}
