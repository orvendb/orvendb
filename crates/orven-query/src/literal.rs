use crate::{ErrorCode, LanguageError, Span, Symbol, TokenKind, cursor::Cursor};
use orven_core::{cancellation::CancellationToken, value::DocumentValue};
use std::collections::BTreeMap;

pub fn parse_literal(
    source: &str,
    cancel: &CancellationToken,
) -> Result<DocumentValue, LanguageError> {
    let mut parser = LiteralParser {
        cursor: Cursor::new(source, cancel)?,
        nodes: 0,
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
    nodes: usize,
}
impl LiteralParser<'_, '_> {
    fn value(&mut self, depth: usize) -> Result<DocumentValue, LanguageError> {
        let token = self.cursor.current()?;
        self.nodes += 1;
        if depth > 64 || self.nodes > 32768 {
            return Err(LanguageError::new(ErrorCode::Limit, token.span()));
        }
        match token.kind() {
            TokenKind::Symbol(Symbol::LeftBrace) => self.object(depth),
            TokenKind::Symbol(Symbol::LeftBracket) => self.array(depth),
            TokenKind::String => {
                self.cursor.bump()?;
                crate::decode_string(self.cursor.raw(token)?)
                    .map(DocumentValue::String)
                    .map_err(|e| LanguageError::new(e.category(), token.span()))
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
                crate::parse_numeric(raw)
                    .map_err(|e| LanguageError::new(e.category(), span))?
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
            if fields.len() >= 1024 {
                return Err(LanguageError::new(ErrorCode::Limit, span));
            }
            self.cursor.expect(Symbol::Colon)?;
            let value = self.value(depth + 1)?;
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
            if values.len() >= 32768 {
                return Err(LanguageError::new(
                    ErrorCode::Limit,
                    self.cursor.current()?.span(),
                ));
            }
            let value = self.value(depth + 1)?;
            values.try_reserve(1)?;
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
