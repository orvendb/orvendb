use crate::{ErrorCode, ExprArena, ExprId, ExprKind, LanguageError, ObjectField, Span};
use orven_core::value::DocumentValue;

pub(crate) fn path_prefix(left: &crate::FieldPath, right: &crate::FieldPath) -> bool {
    left.root() == right.root()
        && left.segments().len() <= right.segments().len()
        && left
            .segments()
            .iter()
            .zip(right.segments())
            .all(|(a, b)| match (a, b) {
                (crate::PathSegment::Field(a), crate::PathSegment::Field(b)) => {
                    a.as_str() == b.as_str()
                }
                (crate::PathSegment::Index(a), crate::PathSegment::Index(b)) => a == b,
                _ => false,
            })
}

impl ExprArena {
    pub(crate) fn boolean(&self, id: ExprId) -> Result<bool, LanguageError> {
        match self.syntax(id)?.kind() {
            ExprKind::Literal(DocumentValue::Boolean(value)) => Ok(*value),
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn natural(&self, id: ExprId, positive: bool) -> Result<Option<u64>, LanguageError> {
        let value = match self.syntax(id)?.kind() {
            ExprKind::Binding(_) => return Ok(None),
            ExprKind::Literal(DocumentValue::Integer(n)) => u64::try_from(*n).ok(),
            ExprKind::Literal(DocumentValue::Unsigned(n)) => Some(*n),
            _ => None,
        }
        .filter(|n| !positive || *n > 0)
        .ok_or_else(|| self.invalid(id))?;
        Ok(Some(value))
    }
    pub(crate) fn revision(&self, id: ExprId) -> Result<(), LanguageError> {
        if !self.binding(id)? {
            self.string_value(id)?
                .parse::<orven_core::Revision>()
                .map_err(|_| self.invalid(id))?;
        }
        Ok(())
    }
    pub(crate) fn data_expression(
        &self,
        id: ExprId,
        bindings: bool,
        cancel: &orven_core::cancellation::CancellationToken,
    ) -> Result<(), LanguageError> {
        crate::lexer::check_cancel(cancel, self.syntax(id)?.span().start())?;
        match self.syntax(id)?.kind() {
            ExprKind::Literal(_) => Ok(()),
            ExprKind::Binding(_) if bindings => Ok(()),
            ExprKind::Array(values) => {
                for value in values {
                    self.data_expression(*value, bindings, cancel)?;
                }
                Ok(())
            }
            ExprKind::Object(fields) => {
                for field in fields {
                    if field.assignment_path().is_some() {
                        return Err(self.invalid(id));
                    }
                    self.data_expression(field.value(), bindings, cancel)?;
                }
                Ok(())
            }
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn syntax(&self, id: ExprId) -> Result<&crate::ExprNode, LanguageError> {
        self.node(id)
            .ok_or_else(|| LanguageError::new(ErrorCode::InvalidArgument, Span::at(0, 0)))
    }
    pub(crate) fn invalid(&self, id: ExprId) -> LanguageError {
        LanguageError::new(
            ErrorCode::InvalidArgument,
            self.node(id).map_or(Span::at(0, 0), |n| n.span()),
        )
    }
    pub(crate) fn object_fields(&self, id: ExprId) -> Result<&[ObjectField], LanguageError> {
        match self.syntax(id)?.kind() {
            ExprKind::Object(fields) => Ok(fields),
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn arguments(&self, id: ExprId, allowed: &[&str]) -> Result<(), LanguageError> {
        for field in self.object_fields(id)? {
            if field.assignment_path().is_some() || !allowed.contains(&field.name()) {
                return Err(LanguageError::new(ErrorCode::InvalidArgument, field.span()));
            }
        }
        Ok(())
    }
    pub(crate) fn argument(&self, id: ExprId, name: &str) -> Result<Option<ExprId>, LanguageError> {
        Ok(self
            .object_fields(id)?
            .iter()
            .find(|f| f.name() == name)
            .map(ObjectField::value))
    }
    pub(crate) fn required(&self, id: ExprId, name: &str) -> Result<ExprId, LanguageError> {
        self.argument(id, name)?.ok_or_else(|| self.invalid(id))
    }
    pub(crate) fn string_value(&self, id: ExprId) -> Result<&str, LanguageError> {
        match self.syntax(id)?.kind() {
            ExprKind::Literal(DocumentValue::String(value)) => Ok(value),
            _ => Err(self.invalid(id)),
        }
    }
    pub(crate) fn binding(&self, id: ExprId) -> Result<bool, LanguageError> {
        Ok(matches!(self.syntax(id)?.kind(), ExprKind::Binding(_)))
    }
}
