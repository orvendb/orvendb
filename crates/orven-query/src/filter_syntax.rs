use crate::{BinaryOperator as B, ExprArena, ExprId, ExprKind, LanguageError, UnaryOperator as U};
use orven_core::{cancellation::CancellationToken, value::DocumentValue};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TypedFilter {
    root: ExprId,
}
impl TypedFilter {
    pub fn root(self) -> ExprId {
        self.root
    }
}
impl ExprArena {
    pub fn filter(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<TypedFilter, LanguageError> {
        self.filter_node(root, true, cancel)?;
        Ok(TypedFilter { root })
    }
    fn filter_node(
        &self,
        id: ExprId,
        predicate: bool,
        cancel: &CancellationToken,
    ) -> Result<(), LanguageError> {
        crate::lexer::check_cancel(cancel, self.syntax(id)?.span().start())?;
        match self.syntax(id)?.kind() {
            ExprKind::Literal(value)
                if !predicate
                    || matches!(value, DocumentValue::Boolean(_) | DocumentValue::Null) =>
            {
                Ok(())
            }
            ExprKind::Path(_) => {
                self.field_path(id)?;
                Ok(())
            }
            ExprKind::Binding(_) => Ok(()),
            ExprKind::Group(inner) => self.filter_node(*inner, predicate, cancel),
            ExprKind::Call { argument, .. } => self.filter_node(*argument, false, cancel),
            ExprKind::Unary { operator, operand } if *operator == U::Not || !predicate => {
                self.filter_node(*operand, *operator == U::Not, cancel)
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let boolean = matches!(operator, B::And | B::Or);
                if predicate
                    && !boolean
                    && !matches!(
                        operator,
                        B::Equal
                            | B::NotEqual
                            | B::Less
                            | B::LessEqual
                            | B::Greater
                            | B::GreaterEqual
                    )
                {
                    return Err(self.invalid(id));
                }
                self.filter_node(*left, boolean, cancel)?;
                self.filter_node(*right, boolean, cancel)?;
                if matches!(
                    operator,
                    B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
                ) && let (ExprKind::Literal(left), ExprKind::Literal(right)) =
                    (self.syntax(*left)?.kind(), self.syntax(*right)?.kind())
                {
                    crate::compare_values(*operator, left, right).map_err(|e| {
                        LanguageError::new(
                            e.category(),
                            self.syntax(id).map_or(crate::Span::at(0, 0), |n| n.span()),
                        )
                    })?;
                }
                Ok(())
            }
            _ => Err(self.invalid(id)),
        }
    }
}
