use crate::{
    BinaryOperator as B, BindingTypeResolver, BoundScript, ExprId, ExprKind, LanguageError,
    PathRoot, PathSegment, UnaryOperator as U,
};
use orven_core::cancellation::CancellationToken;
use orven_document::ValueType as T;

impl BoundScript<'_, '_> {
    pub(crate) fn boolean_kind(&self, kind: Option<T>, id: ExprId) -> Result<(), LanguageError> {
        if kind.is_some_and(|t| t != T::Boolean) {
            return Err(self.bad(id));
        }
        Ok(())
    }
    pub(crate) fn infer(
        &mut self,
        id: ExprId,
        statement: usize,
        types: &dyn BindingTypeResolver,
        cancel: &CancellationToken,
    ) -> Result<Option<T>, LanguageError> {
        let mut pending = false;
        let result = self.infer_kind(id, statement, types, &mut pending, cancel);
        self.needs_types |= pending;
        result
    }
    pub(crate) fn infer_kind(
        &self,
        id: ExprId,
        statement: usize,
        types: &dyn BindingTypeResolver,
        pending: &mut bool,
        cancel: &CancellationToken,
    ) -> Result<Option<T>, LanguageError> {
        let script = self.script;
        let arena = script.arena();
        let node = arena.syntax(id)?;
        crate::lexer::check_cancel(cancel, node.span().start())?;
        Ok(match node.kind() {
            ExprKind::Literal(value) => crate::value_type(value),
            ExprKind::Binding(_) => crate::value_type(self.value(id)?),
            ExprKind::Path(path) => {
                arena.field_path(id)?;
                if path.root() == PathRoot::Metadata {
                    Some(crate::lifecycle_context::metadata_type(path))
                } else {
                    match types.field_type(statement, path) {
                        Some(T::Any) | None => {
                            *pending = true;
                            None
                        }
                        Some(kind) => Some(kind),
                    }
                }
            }
            ExprKind::Group(inner) => self.infer_kind(*inner, statement, types, pending, cancel)?,
            ExprKind::Array(values) => {
                for value in values {
                    self.infer_kind(*value, statement, types, pending, cancel)?;
                }
                Some(T::Array)
            }
            ExprKind::Object(fields) => {
                for field in fields {
                    self.infer_kind(field.value(), statement, types, pending, cancel)?;
                }
                Some(T::Object)
            }
            ExprKind::Call { argument, .. } => {
                self.infer_kind(*argument, statement, types, pending, cancel)?;
                Some(T::Boolean)
            }
            ExprKind::Unary { operator, operand } => {
                let kind = self.infer_kind(*operand, statement, types, pending, cancel)?;
                if *operator == U::Not {
                    self.boolean_kind(kind, *operand)?;
                    Some(T::Boolean)
                } else {
                    if kind.is_some_and(|kind| {
                        !numeric(kind) || *operator == U::Negate && kind == T::Unsigned
                    }) {
                        return Err(self.bad(id));
                    }
                    kind
                }
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let a = self.infer_kind(*left, statement, types, pending, cancel)?;
                let b = self.infer_kind(*right, statement, types, pending, cancel)?;
                if matches!(operator, B::And | B::Or) {
                    self.boolean_kind(a, *left)?;
                    self.boolean_kind(b, *right)?;
                    Some(T::Boolean)
                } else if matches!(
                    operator,
                    B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
                ) {
                    if let (Some(a), Some(b)) = (a, b) {
                        crate::comparison_types(*operator, a, b).map_err(|_| self.bad(id))?;
                    }
                    self.metadata_operand(*left, *right)?;
                    self.metadata_operand(*right, *left)?;
                    Some(T::Boolean)
                } else {
                    if a.is_some_and(|kind| !numeric(kind))
                        || b.is_some_and(|kind| !numeric(kind))
                        || matches!((a,b),(Some(a),Some(b))if a!=b)
                    {
                        return Err(self.bad(id));
                    }
                    a.or(b)
                }
            }
            _ => return Err(self.bad(id)),
        })
    }
    fn metadata_operand(&self, path: ExprId, value: ExprId) -> Result<(), LanguageError> {
        let arena = self.script.arena();
        let ExprKind::Path(path) = arena.syntax(path)?.kind() else {
            return Ok(());
        };
        if path.root() != PathRoot::Metadata {
            return Ok(());
        }
        if !matches!(
            arena.syntax(value)?.kind(),
            ExprKind::Literal(_) | ExprKind::Binding(_)
        ) {
            return Ok(());
        }
        let value_data = self.value(value)?;
        if path.segments().first().is_some_and(
            |s| matches!(s,PathSegment::Field(n) if matches!(n.as_str(),"VALID"|"valid")),
        ) {
            return if matches!(value_data, orven_core::value::DocumentValue::Boolean(_)) {
                Ok(())
            } else {
                Err(self.bad(value))
            };
        }
        if matches!(value_data, orven_core::value::DocumentValue::Null) {
            return Ok(());
        }
        if matches!(path.segments().first(),Some(PathSegment::Field(n)) if n.as_str()=="stateVersion")
        {
            return if matches!(value_data, orven_core::value::DocumentValue::Unsigned(_)) {
                Ok(())
            } else {
                Err(self.bad(value))
            };
        }
        let orven_core::value::DocumentValue::String(text) = value_data else {
            return Err(self.bad(value));
        };
        match path.segments() {
            [PathSegment::Field(name)] if name.as_str() == "id" => {
                text.parse::<orven_core::RecordId>()
                    .map_err(|_| self.bad(value))?;
            }
            [PathSegment::Field(name)] if matches!(name.as_str(), "revision" | "stateRevision") => {
                text.parse::<orven_core::Revision>()
                    .map_err(|_| self.bad(value))?;
            }
            [PathSegment::Field(name)] if name.as_str() == "state" => {
                orven_tx::state::StateName::new(text).map_err(|_| self.bad(value))?;
            }
            _ => return Err(self.bad(value)),
        }
        Ok(())
    }
}
fn numeric(kind: T) -> bool {
    matches!(kind, T::Integer | T::Unsigned | T::Float | T::Decimal)
}
