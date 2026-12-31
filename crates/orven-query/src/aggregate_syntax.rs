use crate::{ErrorCode, ExprArena, ExprId, ExprKind, LanguageError};
use orven_core::cancellation::CancellationToken;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateKind {
    Count,
    Sum,
    Average,
    Minimum,
    Maximum,
}
impl AggregateKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Average => "avg",
            Self::Minimum => "min",
            Self::Maximum => "max",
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
                "sum" => AggregateKind::Sum,
                "avg" => AggregateKind::Average,
                "min" => AggregateKind::Minimum,
                "max" => AggregateKind::Maximum,
                _ => {
                    return Err(LanguageError::new(
                        ErrorCode::ExecutionUnsupported,
                        self.syntax(op)?.span(),
                    ));
                }
            };
            let field = self.argument(entry.value(), "field")?;
            if kind != AggregateKind::Count && field.is_none() {
                return Err(self.invalid(entry.value()));
            }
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

impl AggregateKind {
    pub(crate) fn output_type(
        self,
        input: Option<crate::ValueType>,
    ) -> Result<Option<crate::ValueType>, crate::ExecutionError> {
        if self == Self::Count {
            return Ok(Some(crate::ValueType::Unsigned));
        }
        if matches!(self, Self::Minimum | Self::Maximum) {
            if input.is_some_and(|kind| {
                matches!(kind, crate::ValueType::Object | crate::ValueType::Array)
            }) {
                return Err(crate::execution_error::failure(
                    crate::ErrorCode::TypeMismatch,
                ));
            }
            return Ok(input.filter(|k| *k != crate::ValueType::Any));
        }
        if input.is_some_and(|kind| {
            !matches!(
                kind,
                crate::ValueType::Integer
                    | crate::ValueType::Unsigned
                    | crate::ValueType::Float
                    | crate::ValueType::Decimal
                    | crate::ValueType::Any
            )
        }) {
            return Err(crate::execution_error::failure(
                crate::ErrorCode::TypeMismatch,
            ));
        }
        Ok(input.filter(|k| *k != crate::ValueType::Any).map(|kind| {
            if self == Self::Average && kind != crate::ValueType::Float {
                crate::ValueType::Decimal
            } else {
                kind
            }
        }))
    }
}
