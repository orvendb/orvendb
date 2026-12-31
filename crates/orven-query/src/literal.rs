use crate::{ErrorCode, LanguageError, Span, Symbol, TokenKind, cursor::Cursor};
use orven_core::{cancellation::CancellationToken, value::DocumentValue};
use std::collections::BTreeMap;

pub fn parse_literal(
    source: &str,
    cancel: &CancellationToken,
) -> Result<DocumentValue, LanguageError> {
    parse_literal_with_limits(source, crate::LanguageLimits::default(), cancel)
}
pub fn parse_literal_with_limits(
    source: &str,
    limits: crate::LanguageLimits,
    cancel: &CancellationToken,
) -> Result<DocumentValue, LanguageError> {
    let mut parser = LiteralParser {
        cursor: Cursor::with_limits(source, limits, cancel)?,
    };
    let value = parser.value(1)?;
    let end = parser.cursor.current()?;
    if end.kind() != TokenKind::End {
        return Err(LanguageError::new(ErrorCode::UnexpectedToken, end.span()));
    }
    orven_document::measure_value(&value, orven_document::ValueLimits::default())
        .map_err(|_| LanguageError::new(ErrorCode::Limit, Span::at(0, source.len())))?;
    Ok(value)
}
struct LiteralParser<'source, 'cancel> {
    cursor: Cursor<'source, 'cancel>,
}
impl LiteralParser<'_, '_> {
    fn value(&mut self, depth: usize) -> Result<DocumentValue, LanguageError> {
        let token = self.cursor.current()?;
        self.cursor.lexed.budget.node(depth, token.span())?;
        self.cursor
            .lexed
            .budget
            .charge(size_of::<DocumentValue>(), token.span())?;
        match token.kind() {
            TokenKind::Symbol(Symbol::LeftBrace) => self.object(depth),
            TokenKind::Symbol(Symbol::LeftBracket) => self.array(depth),
            TokenKind::String => {
                self.cursor.bump()?;
                self.cursor
                    .lexed
                    .budget
                    .string(self.cursor.raw(token)?, token.span())
                    .map(DocumentValue::String)
            }
            TokenKind::Identifier => {
                self.cursor.bump()?;
                match self.cursor.raw(token)? {
                    "null" => Ok(DocumentValue::Null),
                    "true" => Ok(DocumentValue::Boolean(true)),
                    "false" => Ok(DocumentValue::Boolean(false)),
                    _ => Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span())),
                }
            }
            TokenKind::Number | TokenKind::Symbol(Symbol::Minus) => {
                let negative = self.cursor.eat(Symbol::Minus)?;
                let number = self.cursor.bump()?;
                let span = Span::at(token.span().start(), number.span().end());
                if number.kind() != TokenKind::Number {
                    return Err(LanguageError::new(ErrorCode::InvalidNumber, span));
                }
                let raw = self.cursor.raw(number)?;
                let signed;
                let raw = if negative {
                    signed = format!("-{raw}");
                    &signed
                } else {
                    raw
                };
                self.cursor
                    .lexed
                    .budget
                    .numeric(raw, span)?
                    .document_value()
                    .ok_or_else(|| LanguageError::new(ErrorCode::InvalidDuration, span))
            }
            _ => Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span())),
        }
    }
    fn object(&mut self, depth: usize) -> Result<DocumentValue, LanguageError> {
        self.cursor.expect(Symbol::LeftBrace)?;
        let mut fields = BTreeMap::new();
        if self.cursor.eat(Symbol::RightBrace)? {
            return Ok(DocumentValue::Object(fields));
        }
        loop {
            let (key, span) = self.cursor.key()?;
            if fields.contains_key(&key) {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
            }
            if fields.len() >= self.cursor.lexed.limits().maximum_fields {
                return Err(LanguageError::new(ErrorCode::Limit, span));
            }
            self.cursor.expect(Symbol::Colon)?;
            let value = self.value(depth + 1)?;
            self.cursor.lexed.budget.charge(2048, span)?;
            fields.insert(key, value);
            if self.cursor.eat(Symbol::RightBrace)? {
                break;
            }
            self.cursor.expect(Symbol::Comma)?;
            if self.cursor.eat(Symbol::RightBrace)? {
                break;
            }
        }
        Ok(DocumentValue::Object(fields))
    }
    fn array(&mut self, depth: usize) -> Result<DocumentValue, LanguageError> {
        self.cursor.expect(Symbol::LeftBracket)?;
        let mut values = Vec::new();
        if self.cursor.eat(Symbol::RightBracket)? {
            return Ok(DocumentValue::Array(values));
        }
        loop {
            if values.len() >= self.cursor.lexed.limits().maximum_array_entries {
                return Err(LanguageError::new(
                    ErrorCode::Limit,
                    self.cursor.current()?.span(),
                ));
            }
            let value = self.value(depth + 1)?;
            self.cursor.lexed.budget.reserve(
                &mut values,
                1,
                self.cursor.lexed.limits().maximum_array_entries,
                self.cursor.current()?.span(),
            )?;
            values.push(value);
            if self.cursor.eat(Symbol::RightBracket)? {
                break;
            }
            self.cursor.expect(Symbol::Comma)?;
            if self.cursor.eat(Symbol::RightBracket)? {
                break;
            }
        }
        Ok(DocumentValue::Array(values))
    }
}
