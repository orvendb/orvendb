use crate::{
    ErrorCode, EvaluationContext, ExprArena, ExprKind, FieldPath, LanguageError, PathRoot,
    PathSegment, SortKey, SortPath, Span,
};
use orven_core::{
    RecordId, Revision,
    cancellation::CancellationToken,
    value::{DocumentValue as V, FieldValue},
};
use orven_document::ValueLimits;
use std::collections::BTreeMap;

pub trait ParameterProvider {
    fn parameter(&self, name: &str) -> Option<&V>;
}
impl ParameterProvider for BTreeMap<String, V> {
    fn parameter(&self, name: &str) -> Option<&V> {
        self.get(name)
    }
}
pub struct RecordMetadata {
    state: V,
    state_version: V,
    state_revision: V,
    lifecycle: V,
    valid: V,
    id: V,
    revision: V,
}
impl RecordMetadata {
    pub fn new(id: RecordId, revision: Revision) -> Self {
        Self {
            state: V::Null,
            state_version: V::Null,
            state_revision: V::Null,
            lifecycle: V::Null,
            valid: V::Boolean(true),
            id: V::String(id.into_string()),
            revision: V::String(revision.to_string()),
        }
    }
}
impl RecordMetadata {
    pub fn with_lifecycle(mut self, details: Option<&V>) -> Self {
        if let Some(details) = details {
            self.lifecycle = details.clone();
            if let FieldValue::Present(value) = details.field("businessState") {
                self.state = value.clone();
            }
            if let FieldValue::Present(value) = details.field("businessStateRevision") {
                self.state_revision = value.clone();
            }
            if let FieldValue::Present(value) = details.field("stateVersion") {
                self.state_version = value.clone();
            }
            if let FieldValue::Present(valid) = details.field("valid") {
                self.valid = valid.clone();
            }
        }
        self
    }
}
pub struct RecordContext<'a> {
    document: &'a V,
    metadata: &'a RecordMetadata,
    parameters: &'a dyn ParameterProvider,
    cancel: &'a CancellationToken,
}
impl<'a> RecordContext<'a> {
    pub fn new(
        document: &'a V,
        metadata: &'a RecordMetadata,
        parameters: &'a dyn ParameterProvider,
        cancel: &'a CancellationToken,
    ) -> Result<Self, LanguageError> {
        Self::with_limits(
            document,
            metadata,
            parameters,
            ValueLimits::default(),
            cancel,
        )
    }
    pub fn with_limits(
        document: &'a V,
        metadata: &'a RecordMetadata,
        parameters: &'a dyn ParameterProvider,
        limits: ValueLimits,
        cancel: &'a CancellationToken,
    ) -> Result<Self, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        if !matches!(document, V::Object(_)) {
            return Err(invalid());
        }
        orven_document::measure_value(document, limits)
            .map_err(|_| LanguageError::new(ErrorCode::Limit, Span::at(0, 0)))?;
        Ok(Self {
            document,
            metadata,
            parameters,
            cancel,
        })
    }
    fn lookup(
        &self,
        root: PathRoot,
        segments: &[PathSegment],
    ) -> Result<FieldValue<'_>, LanguageError> {
        crate::lexer::check_cancel(self.cancel, 0)?;
        if segments.is_empty() || segments.len() > 64 {
            return Err(invalid());
        }
        if root == PathRoot::Metadata {
            return match segments {
                [PathSegment::Field(name)] => match name.as_str() {
                    "state" => Ok(FieldValue::Present(&self.metadata.state)),
                    "stateRevision" => Ok(FieldValue::Present(&self.metadata.state_revision)),
                    "stateVersion" => Ok(FieldValue::Present(&self.metadata.state_version)),
                    "lifecycle" => Ok(FieldValue::Present(&self.metadata.lifecycle)),
                    "VALID" | "valid" => Ok(FieldValue::Present(&self.metadata.valid)),
                    "id" => Ok(FieldValue::Present(&self.metadata.id)),
                    "revision" => Ok(FieldValue::Present(&self.metadata.revision)),
                    _ => Err(invalid()),
                },
                _ => Err(invalid()),
            };
        }
        let mut value = self.document;
        for segment in segments {
            crate::lexer::check_cancel(self.cancel, 0)?;
            let next = match (segment, value) {
                (PathSegment::Field(name), V::Object(fields)) => fields.get(name.as_str()),
                (PathSegment::Index(index), V::Array(values)) if *index < 65536 => {
                    values.get(*index as usize)
                }
                _ => return Err(invalid()),
            };
            let Some(next) = next else {
                return Ok(FieldValue::Missing);
            };
            value = next;
        }
        Ok(FieldValue::Present(value))
    }
    pub fn sort_value(
        &self,
        arena: &ExprArena,
        key: &SortKey,
    ) -> Result<FieldValue<'_>, LanguageError> {
        match key.path {
            SortPath::RecordId => {
                crate::lexer::check_cancel(self.cancel, 0)?;
                Ok(FieldValue::Present(&self.metadata.id))
            }
            SortPath::Field {
                expression,
                segments,
            } => {
                let ExprKind::Path(path) = arena.syntax(expression)?.kind() else {
                    return Err(invalid());
                };
                let segments = path.segments().get(..segments).ok_or_else(invalid)?;
                self.lookup(path.root(), segments)
            }
        }
    }
}
impl EvaluationContext for RecordContext<'_> {
    fn field(&self, path: &FieldPath) -> Result<FieldValue<'_>, LanguageError> {
        self.lookup(path.root(), path.segments())
    }
    fn parameter(&self, name: &str) -> Result<&V, LanguageError> {
        self.parameters
            .parameter(name)
            .ok_or_else(|| LanguageError::new(ErrorCode::BindingMissing, Span::at(0, 0)))
    }
}
fn invalid() -> LanguageError {
    LanguageError::new(ErrorCode::TypeMismatch, Span::at(0, 0))
}
