use crate::{ErrorCode, ExprArena, ExprId, ExprKind, LanguageError, ObjectField, Span};
use orven_core::value::DocumentValue;

impl ExprArena {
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
            if !allowed.contains(&field.name()) {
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
