use crate::{ErrorCode, ExprArena, ExprId, ExprKind, LanguageError};
use orven_core::cancellation::CancellationToken;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateKind {
    Count,
}
impl AggregateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Count => "count",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AggregateSpec {
    pub alias: String,
    pub kind: AggregateKind,
    pub field: Option<ExprId>,
}
impl ExprArena {
    pub(crate) fn aggregate_specs(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<Vec<AggregateSpec>, LanguageError> {
        let Some(id) = self.argument(root, "aggregate")? else {
            return Ok(Vec::new());
        };
        let ExprKind::Object(fields) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        if fields.is_empty() || fields.len() > 64 {
            return Err(self.invalid(id));
        }
        let mut specs = Vec::new();
        specs.try_reserve_exact(fields.len())?;
        for entry in fields {
            crate::lexer::check_cancel(cancel, entry.span().start())?;
            orven_document::check_field_name(entry.name())
                .map_err(|_| self.invalid(entry.value()))?;
            self.arguments(entry.value(), &["op", "field"])?;
            let op = self.required(entry.value(), "op")?;
            let kind = match self.string_value(op)? {
                "count" => AggregateKind::Count,
                _ => {
                    return Err(LanguageError::new(
                        ErrorCode::ExecutionUnsupported,
                        self.syntax(op)?.span(),
                    ));
                }
            };
            let field = self.argument(entry.value(), "field")?;
            if let Some(field) = field {
                self.aggregate_expression(field, cancel)?;
            }
            specs.push(AggregateSpec {
                alias: self.budget.copy(entry.name(), entry.span())?,
                kind,
                field,
            });
        }
        Ok(specs)
    }
    fn aggregate_expression(
        &self,
        id: ExprId,
        cancel: &CancellationToken,
    ) -> Result<(), LanguageError> {
        crate::lexer::check_cancel(cancel, self.syntax(id)?.span().start())?;
        match self.syntax(id)?.kind() {
            ExprKind::Literal(_) | ExprKind::Binding(_) => Ok(()),
            ExprKind::Path(_) => {
                self.field_path(id)?;
                Ok(())
            }
            ExprKind::Group(id)
            | ExprKind::Unary { operand: id, .. }
            | ExprKind::Call { argument: id, .. } => self.aggregate_expression(*id, cancel),
            ExprKind::Binary { left, right, .. } => {
                self.aggregate_expression(*left, cancel)?;
                self.aggregate_expression(*right, cancel)
            }
            _ => Err(self.invalid(id)),
        }
    }
}
