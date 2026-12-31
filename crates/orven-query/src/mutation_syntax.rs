use crate::{
    BinaryOperator, ErrorCode, ExprArena, ExprId, ExprKind, FieldPath, Identifier, LanguageError,
    ObjectField, PathRoot, PathSegment, Span, Symbol, TokenKind, UnaryOperator,
    expression::ExpressionParser,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationMode {
    One,
    Many,
}
pub struct MutationExpectation {
    pub matched: Option<ExprId>,
    pub revision: Option<ExprId>,
}
pub struct MutationSelection {
    pub filter: Option<ExprId>,
    pub predicate: Option<crate::TypedFilter>,
    pub all: bool,
    pub mode: MutationMode,
    pub expect: MutationExpectation,
}
impl MutationSelection {
    pub fn default_expected_matches(&self) -> Option<u64> {
        if self.expect.matched.is_none() && self.mode == MutationMode::One {
            Some(1)
        } else {
            None
        }
    }
}
pub struct Assignment {
    pub path: ExprId,
    pub value: ExprId,
}
pub struct DocumentUpdate {
    pub selection: MutationSelection,
    pub set: Vec<Assignment>,
    pub unset: Vec<ExprId>,
}
pub struct DocumentDelete {
    pub selection: MutationSelection,
}
impl ExprArena {
    pub(crate) fn document_delete(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<DocumentDelete, LanguageError> {
        self.arguments(root, &["filter", "all", "mode", "expect"])?;
        Ok(DocumentDelete {
            selection: self.mutation_selection(root, cancel)?,
        })
    }
    fn constant_boolean(&self, id: ExprId) -> Option<bool> {
        match self.node(id)?.kind() {
            ExprKind::Literal(DocumentValue::Boolean(value)) => Some(*value),
            ExprKind::Group(inner) => self.constant_boolean(*inner),
            ExprKind::Unary {
                operator: UnaryOperator::Not,
                operand,
            } => self.constant_boolean(*operand).map(|v| !v),
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                let left = self.constant_boolean(*left);
                let right = self.constant_boolean(*right);
                match operator {
                    BinaryOperator::And if left == Some(false) || right == Some(false) => {
                        Some(false)
                    }
                    BinaryOperator::Or if left == Some(true) || right == Some(true) => Some(true),
                    BinaryOperator::And => Some(left? && right?),
                    BinaryOperator::Or => Some(left? || right?),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    fn has_record_path(
        &self,
        id: ExprId,
        cancel: &CancellationToken,
    ) -> Result<bool, LanguageError> {
        crate::lexer::check_cancel(cancel, self.syntax(id)?.span().start())?;
        Ok(match self.syntax(id)?.kind() {
            ExprKind::Path(_) => true,
            ExprKind::Group(inner)
            | ExprKind::Unary { operand: inner, .. }
            | ExprKind::Call {
                argument: inner, ..
            } => self.has_record_path(*inner, cancel)?,
            ExprKind::Binary { left, right, .. } => {
                self.has_record_path(*left, cancel)? || self.has_record_path(*right, cancel)?
            }
            _ => false,
        })
    }
    pub(crate) fn mutation_selection(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<MutationSelection, LanguageError> {
        let mode = match self.argument(root, "mode")? {
            None => MutationMode::One,
            Some(id) => match self.string_value(id)? {
                "one" => MutationMode::One,
                "many" => MutationMode::Many,
                _ => return Err(self.invalid(id)),
            },
        };
        let filter = self.argument(root, "filter")?;
        let all_id = self.argument(root, "all")?;
        let all = all_id
            .map(|id| self.boolean(id))
            .transpose()?
            .unwrap_or(false);
        if let Some(id) = filter {
            if all_id.is_some()
                || !self.has_record_path(id, cancel)?
                || self.constant_boolean(id) == Some(true)
            {
                return Err(self.invalid(id));
            }
        } else if !all || mode != MutationMode::Many {
            return Err(self.invalid(root));
        }
        let expect_id = self.argument(root, "expect")?;
        let expect = if let Some(id) = expect_id {
            self.arguments(id, &["matched", "revision"])?;
            let matched = self.argument(id, "matched")?;
            if let Some(count) = matched {
                let count_value = self.natural(count, false)?;
                if mode == MutationMode::One && count_value.is_some_and(|n| n != 1) {
                    return Err(self.invalid(count));
                }
            }
            let revision = self.argument(id, "revision")?;
            if let Some(revision) = revision {
                if mode != MutationMode::One {
                    return Err(self.invalid(revision));
                }
                self.revision(revision)?;
            }
            if matched.is_none() && revision.is_none() {
                return Err(self.invalid(id));
            }
            MutationExpectation { matched, revision }
        } else {
            MutationExpectation {
                matched: None,
                revision: None,
            }
        };
        Ok(MutationSelection {
            filter,
            predicate: filter.map(|id| self.filter(id, cancel)).transpose()?,
            all,
            mode,
            expect,
        })
    }
    fn writable_path(&self, id: ExprId) -> Result<&FieldPath, LanguageError> {
        let ExprKind::Path(path) = self.syntax(id)?.kind() else {
            return Err(self.invalid(id));
        };
        if path.root() != PathRoot::Document {
            return Err(self.invalid(id));
        }
        for segment in path.segments() {
            if let PathSegment::Field(name) = segment {
                orven_document::check_field_name(name.as_str()).map_err(|_| self.invalid(id))?;
            }
        }
        Ok(path)
    }
    fn conflicting_paths(&self, left: ExprId, right: ExprId) -> Result<bool, LanguageError> {
        let left = self.writable_path(left)?;
        let right = self.writable_path(right)?;
        Ok(
            crate::arguments::path_prefix(left, right)
                || crate::arguments::path_prefix(right, left),
        )
    }
    pub(crate) fn document_update(
        &self,
        root: ExprId,
        cancel: &CancellationToken,
    ) -> Result<DocumentUpdate, LanguageError> {
        self.arguments(root, &["filter", "all", "mode", "set", "unset", "expect"])?;
        let selection = self.mutation_selection(root, cancel)?;
        let mut set: Vec<Assignment> = Vec::new();
        if let Some(id) = self.argument(root, "set")? {
            for field in self.object_fields(id)? {
                crate::lexer::check_cancel(cancel, field.span().start())?;
                let path = field.assignment_path().ok_or_else(|| self.invalid(id))?;
                self.writable_path(path)?;
                for assignment in &set {
                    if self.conflicting_paths(assignment.path, path)? {
                        return Err(self.invalid(path));
                    }
                }
                self.budget.reserve(
                    &mut set,
                    1,
                    256.min(self.budget.limits().maximum_fields),
                    field.span(),
                )?;
                set.push(Assignment {
                    path,
                    value: field.value(),
                });
            }
        }
        let mut unset = Vec::new();
        if let Some(id) = self.argument(root, "unset")? {
            let ExprKind::Array(paths) = self.syntax(id)?.kind() else {
                return Err(self.invalid(id));
            };
            for path in paths {
                crate::lexer::check_cancel(cancel, self.syntax(*path)?.span().start())?;
                self.writable_path(*path)?;
                for other in &unset {
                    if self.conflicting_paths(*other, *path)? {
                        return Err(self.invalid(*path));
                    }
                }
                for assignment in &set {
                    if self.conflicting_paths(assignment.path, *path)? {
                        return Err(self.invalid(*path));
                    }
                }
                if set.len() + unset.len() >= 256 {
                    return Err(self.invalid(*path));
                }
                self.budget.reserve(
                    &mut unset,
                    1,
                    self.budget.limits().maximum_array_entries.min(256),
                    self.syntax(*path)?.span(),
                )?;
                unset.push(*path);
            }
        }
        if set.is_empty() && unset.is_empty() {
            return Err(self.invalid(root));
        }
        Ok(DocumentUpdate {
            selection,
            set,
            unset,
        })
    }
}
impl ExpressionParser<'_, '_> {
    pub(crate) fn update_body(&mut self) -> Result<ExprId, LanguageError> {
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        let mut fields: Vec<ObjectField> = Vec::new();
        while self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            let (name, span) = self.cursor.key()?;
            if fields.iter().any(|f| f.name() == name) {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
            }
            self.cursor.expect(Symbol::Colon)?;
            let value = if name == "set" {
                self.assignment_object()?
            } else {
                self.expression(0, 2)?
            };
            self.cursor.lexed.budget.reserve(
                &mut fields,
                1,
                self.cursor.lexed.limits().maximum_fields,
                span,
            )?;
            fields.push(ObjectField {
                name,
                span,
                value,
                assignment_path: None,
            });
            if !self.cursor.eat(Symbol::Comma)? {
                break;
            }
        }
        let end = self.cursor.expect(Symbol::RightBrace)?.span().end();
        self.arena.push(
            ExprKind::Object(fields),
            Span::at(opening.span().start(), end),
        )
    }
    fn assignment_object(&mut self) -> Result<ExprId, LanguageError> {
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        let mut fields = Vec::new();
        while self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            let first = self.cursor.current()?;
            let path = if first.kind() == TokenKind::String {
                let (name, span) = self.cursor.key()?;
                let mut segments = Vec::new();
                self.cursor
                    .lexed
                    .budget
                    .reserve(&mut segments, 1, 1, span)?;
                segments.push(PathSegment::Field(Identifier::field(name)));
                self.arena.push(
                    ExprKind::Path(FieldPath {
                        root: PathRoot::Document,
                        segments,
                    }),
                    span,
                )?
            } else {
                let first = self.cursor.bump()?;
                self.path(first)?
            };
            let span = self.arena.syntax(path)?.span();
            let name = self.cursor.lexed.budget.copy(
                self.cursor
                    .lexed
                    .source
                    .get(span.start()..span.end())
                    .ok_or_else(|| self.arena.invalid(path))?,
                span,
            )?;
            self.cursor.expect(Symbol::Colon)?;
            let value = self.expression(0, 3)?;
            self.cursor.lexed.budget.reserve(
                &mut fields,
                1,
                self.cursor.lexed.limits().maximum_fields.min(256),
                span,
            )?;
            fields.push(ObjectField {
                name,
                span,
                value,
                assignment_path: Some(path),
            });
            if !self.cursor.eat(Symbol::Comma)? {
                break;
            }
        }
        let end = self.cursor.expect(Symbol::RightBrace)?.span().end();
        self.arena.push(
            ExprKind::Object(fields),
            Span::at(opening.span().start(), end),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MutationCardinality {
    pub maximum_matches: usize,
    pub expected_matches: Option<u64>,
    pub selects_all: bool,
}
impl crate::BoundScript<'_, '_> {
    pub fn mutation_cardinality(
        &self,
        selection: &MutationSelection,
    ) -> Result<MutationCardinality, crate::LanguageError> {
        let expected = selection
            .expect
            .matched
            .map(|id| self.natural(id, false))
            .transpose()?
            .or(selection.default_expected_matches());
        if selection.mode == MutationMode::One && expected != Some(1) {
            return Err(crate::LanguageError::new(
                crate::ErrorCode::InvalidArgument,
                crate::Span::at(0, 0),
            ));
        }
        Ok(MutationCardinality {
            maximum_matches: if selection.mode == MutationMode::One {
                1
            } else {
                256
            },
            expected_matches: expected,
            selects_all: selection.all,
        })
    }
}

impl MutationCardinality {
    pub fn check_actual(self, matched: u64) -> Result<(), crate::ExecutionError> {
        if matched > self.maximum_matches as u64
            || self
                .expected_matches
                .is_some_and(|expected| expected != matched)
        {
            return Err(crate::execution_error::failure(
                crate::ErrorCode::PreconditionFailed,
            ));
        }
        Ok(())
    }
}
