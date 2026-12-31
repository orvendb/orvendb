use crate::{
    BinaryOperator as B, BoundParameters, BoundScript, EvaluationContext, ExprId, ExprKind,
    FieldPath, LanguageError, ParameterProvider, TruthValue as T, UnaryOperator as U,
};
use orven_core::{
    cancellation::CancellationToken,
    value::{DocumentValue, FieldValue},
};

struct ParametersContext<'a>(&'a BoundParameters<'a>);
impl EvaluationContext for ParametersContext<'_> {
    fn field(&self, _: &FieldPath) -> Result<FieldValue<'_>, LanguageError> {
        Ok(FieldValue::Missing)
    }
    fn parameter(&self, name: &str) -> Result<&DocumentValue, LanguageError> {
        self.0
            .parameter(name)
            .ok_or_else(|| LanguageError::new(crate::ErrorCode::BindingType, crate::Span::at(0, 0)))
    }
}
impl BoundScript<'_, '_> {
    fn depends_on_record(
        &self,
        id: ExprId,
        cancel: &CancellationToken,
    ) -> Result<bool, LanguageError> {
        let arena = self.script.arena();
        let node = arena.syntax(id)?;
        crate::lexer::check_cancel(cancel, node.span().start())?;
        Ok(match node.kind() {
            ExprKind::Path(_) => true,
            ExprKind::Group(id)
            | ExprKind::Unary { operand: id, .. }
            | ExprKind::Call { argument: id, .. } => self.depends_on_record(*id, cancel)?,
            ExprKind::Binary { left, right, .. } => {
                self.depends_on_record(*left, cancel)? || self.depends_on_record(*right, cancel)?
            }
            _ => false,
        })
    }
    fn constant_truth(
        &self,
        id: ExprId,
        cancel: &CancellationToken,
    ) -> Result<Option<T>, LanguageError> {
        let arena = self.script.arena();
        let node = arena.syntax(id)?;
        crate::lexer::check_cancel(cancel, node.span().start())?;
        match node.kind() {
            ExprKind::Group(inner) => self.constant_truth(*inner, cancel),
            ExprKind::Unary {
                operator: U::Not,
                operand,
            } => Ok(self.constant_truth(*operand, cancel)?.map(|v| match v {
                T::True => T::False,
                T::False => T::True,
                T::Unknown => T::Unknown,
            })),
            ExprKind::Binary {
                operator,
                left,
                right,
            } if matches!(operator, B::And | B::Or) => {
                let left = self.constant_truth(*left, cancel)?;
                if *operator == B::And && left == Some(T::False) {
                    return Ok(left);
                }
                if *operator == B::Or && left == Some(T::True) {
                    return Ok(left);
                }
                let right = if left.is_some() {
                    self.constant_truth(*right, cancel)?
                } else {
                    self.constant_truth(*right, cancel).ok().flatten()
                };
                Ok(match (operator, left, right) {
                    (B::Or, _, Some(T::True)) => Some(T::True),
                    (B::And, _, Some(T::False)) => Some(T::False),
                    (_, Some(left), Some(right)) => Some(match (operator, left, right) {
                        (B::And, T::True, T::True) => T::True,
                        (B::Or, T::False, T::False) => T::False,
                        _ => T::Unknown,
                    }),
                    _ => None,
                })
            }
            _ if !self.depends_on_record(id, cancel)? => Ok(Some(T::from_value(
                arena
                    .evaluate(id, &ParametersContext(&self.parameters), cancel)?
                    .value(),
            )?)),
            _ => Ok(None),
        }
    }
    pub(crate) fn check_selection(
        &self,
        selection: &crate::MutationSelection,
        cancel: &CancellationToken,
    ) -> Result<(), LanguageError> {
        if let Some(filter) = selection.predicate
            && self.constant_truth(filter.root(), cancel)? == Some(T::True)
        {
            return Err(self.bad(filter.root()));
        }
        Ok(())
    }
}
