use crate::{
    ErrorCode, ExprId, ExprKind, LanguageError, Span, Symbol, TokenKind,
    expression::ExpressionParser,
};
use std::collections::HashSet;

pub struct ObjectField {
    pub(crate) name: String,
    pub(crate) span: Span,
    pub(crate) value: ExprId,
    pub(crate) assignment_path: Option<ExprId>,
}
impl ObjectField {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn value(&self) -> ExprId {
        self.value
    }
    pub fn assignment_path(&self) -> Option<ExprId> {
        self.assignment_path
    }
    pub(crate) fn heap_bytes(&self) -> usize {
        self.name.capacity()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PureFunction {
    Exists,
    IsNull,
}
impl PureFunction {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "exists" => Some(Self::Exists),
            "isNull" => Some(Self::IsNull),
            _ => None,
        }
    }
}
impl ExpressionParser<'_, '_> {
    pub(crate) fn array(&mut self, start: Span, depth: usize) -> Result<ExprId, LanguageError> {
        let mut values = Vec::new();
        if self.cursor.eat(Symbol::RightBracket)? {
            return self.arena.push(
                ExprKind::Array(values),
                Span::at(
                    start.start(),
                    self.cursor
                        .lexed
                        .tokens
                        .get(self.cursor.position.saturating_sub(1))
                        .map_or(start.end(), |t| t.span().end()),
                ),
            );
        }
        loop {
            if values.len() >= self.cursor.lexed.limits().maximum_array_entries {
                return Err(LanguageError::new(
                    ErrorCode::Limit,
                    self.cursor.current()?.span(),
                ));
            }
            let value = self.expression(0, depth + 1)?;
            self.cursor.lexed.budget.reserve(
                &mut values,
                1,
                self.cursor.lexed.limits().maximum_array_entries,
                start,
            )?;
            values.push(value);
            if self.cursor.current()?.kind() == TokenKind::Symbol(Symbol::RightBracket) {
                break;
            }
            self.cursor.expect(Symbol::Comma)?;
            if self.cursor.current()?.kind() == TokenKind::Symbol(Symbol::RightBracket) {
                break;
            }
        }
        let end = self.cursor.expect(Symbol::RightBracket)?.span().end();
        self.arena
            .push(ExprKind::Array(values), Span::at(start.start(), end))
    }
    pub(crate) fn object(&mut self, start: Span, depth: usize) -> Result<ExprId, LanguageError> {
        let mut fields = Vec::new();
        let mut names = HashSet::new();
        let mut name_memory = self.cursor.lexed.budget.temporary(0, start)?;
        if self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            loop {
                if fields.len() >= self.cursor.lexed.limits().maximum_fields {
                    return Err(LanguageError::new(
                        ErrorCode::Limit,
                        self.cursor.current()?.span(),
                    ));
                }
                let (name, span) = self.cursor.key()?;
                name_memory.add(128 + name.capacity(), span)?;
                names.try_reserve(1)?;
                if !names.insert(name.clone()) {
                    return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
                }
                self.cursor.expect(Symbol::Colon)?;
                let value = self.expression(0, depth + 1)?;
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
                if self.cursor.current()?.kind() == TokenKind::Symbol(Symbol::RightBrace) {
                    break;
                }
                self.cursor.expect(Symbol::Comma)?;
                if self.cursor.current()?.kind() == TokenKind::Symbol(Symbol::RightBrace) {
                    break;
                }
            }
        }
        let end = self.cursor.expect(Symbol::RightBrace)?.span().end();
        self.arena
            .push(ExprKind::Object(fields), Span::at(start.start(), end))
    }
    pub(crate) fn call(
        &mut self,
        name: &str,
        start: Span,
        depth: usize,
    ) -> Result<ExprId, LanguageError> {
        let function = PureFunction::parse(name)
            .ok_or_else(|| LanguageError::new(ErrorCode::UnsupportedFunction, start))?;
        self.cursor.expect(Symbol::LeftParen)?;
        let argument = self.expression(0, depth + 1)?;
        let end = self.cursor.expect(Symbol::RightParen)?.span().end();
        self.arena.push(
            ExprKind::Call { function, argument },
            Span::at(start.start(), end),
        )
    }
}
