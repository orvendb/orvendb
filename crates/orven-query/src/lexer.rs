use crate::{
    ErrorCode, LanguageError, MAXIMUM_SOURCE_BYTES, MAXIMUM_TOKENS, Span, Symbol, Token, TokenKind,
};
use orven_core::cancellation::CancellationToken;

pub struct Lexed<'source> {
    pub(crate) source: &'source str,
    pub(crate) tokens: Vec<Token>,
}
impl<'source> Lexed<'source> {
    pub fn source(&self) -> &'source str {
        self.source
    }
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }
}
pub(crate) fn failure(code: ErrorCode, start: usize, end: usize) -> LanguageError {
    LanguageError::new(code, Span::at(start, end))
}
pub(crate) fn check_cancel(cancel: &CancellationToken, at: usize) -> Result<(), LanguageError> {
    if cancel.is_cancelled() {
        return Err(failure(ErrorCode::Cancelled, at, at));
    }
    Ok(())
}
pub(crate) fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}
pub(crate) fn name_continue(c: char) -> bool {
    name_start(c) || c.is_ascii_digit()
}
pub(crate) struct Scanner<'source, 'cancel> {
    pub(crate) source: &'source str,
    pub(crate) position: usize,
    pub(crate) token_start: usize,
    pub(crate) cancel: &'cancel CancellationToken,
}
impl<'source, 'cancel> Scanner<'source, 'cancel> {
    pub(crate) fn new(
        source: &'source str,
        cancel: &'cancel CancellationToken,
    ) -> Result<Self, LanguageError> {
        check_cancel(cancel, 0)?;
        if source.len() > MAXIMUM_SOURCE_BYTES {
            return Err(failure(ErrorCode::Limit, 0, source.len()));
        }
        Ok(Self {
            source,
            position: 0,
            token_start: 0,
            cancel,
        })
    }
    pub(crate) fn rest(&self) -> &'source str {
        self.source.get(self.position..).unwrap_or_default()
    }
    pub(crate) fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    pub(crate) fn advance(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.position += c.len_utf8();
        Some(c)
    }
    pub(crate) fn tick(&self) -> Result<(), LanguageError> {
        check_cancel(self.cancel, self.position)
    }
    fn trivia(&mut self) -> Result<(), LanguageError> {
        loop {
            self.tick()?;
            if self.peek().is_some_and(char::is_whitespace) {
                self.advance();
                continue;
            }
            if self.rest().starts_with("//") {
                while self.peek().is_some_and(|c| c != '\n' && c != '\r') {
                    self.tick()?;
                    self.advance();
                }
                continue;
            }
            if self.rest().starts_with("/*") {
                let start = self.position;
                self.position += 2;
                loop {
                    self.tick()?;
                    if self.rest().starts_with("*/") {
                        self.position += 2;
                        break;
                    }
                    if self.rest().starts_with("/*") {
                        return Err(failure(
                            ErrorCode::UnexpectedToken,
                            self.position,
                            self.position + 2,
                        ));
                    }
                    if self.advance().is_none() {
                        return Err(failure(
                            ErrorCode::UnterminatedComment,
                            start,
                            self.position,
                        ));
                    }
                }
                continue;
            }
            return Ok(());
        }
    }
    pub(crate) fn quoted_identifier(&mut self) -> Result<(), LanguageError> {
        let start = self.position;
        self.advance();
        let mut bytes = 0usize;
        loop {
            self.tick()?;
            match self.advance() {
                Some('`') => {
                    if self.peek() == Some('`') {
                        self.advance();
                        bytes += 1;
                    } else {
                        if bytes == 0 {
                            return Err(failure(
                                ErrorCode::InvalidIdentifier,
                                start,
                                self.position,
                            ));
                        }
                        return Ok(());
                    }
                }
                Some(c) if !c.is_control() => bytes += c.len_utf8(),
                Some(_) => return Err(failure(ErrorCode::InvalidIdentifier, start, self.position)),
                None => {
                    return Err(failure(
                        ErrorCode::UnterminatedIdentifier,
                        start,
                        self.position,
                    ));
                }
            }
            if bytes > 128 {
                return Err(failure(ErrorCode::Limit, start, self.position));
            }
        }
    }
    pub(crate) fn resource_segment(&mut self) -> Result<Token, LanguageError> {
        let start = self.position;
        let kind = if self.peek() == Some('`') {
            self.quoted_identifier()?;
            TokenKind::QuotedIdentifier
        } else {
            while self.peek().is_some_and(|c| name_continue(c) || c == '-') {
                self.advance();
            }
            if self.position == start {
                return Err(failure(ErrorCode::InvalidResource, start, start));
            }
            if self.position - start > 128 {
                return Err(failure(ErrorCode::Limit, start, self.position));
            }
            TokenKind::Identifier
        };
        Ok(Token {
            kind,
            span: Span::at(start, self.position),
        })
    }
    fn resource(&mut self) -> Result<(), LanguageError> {
        let start = self.position;
        self.advance();
        let relative = self.peek() == Some('/');
        if relative {
            self.advance();
        }
        let mut count = 0;
        if relative && self.peek().is_none_or(char::is_whitespace) {
            return Ok(());
        }
        loop {
            self.tick()?;
            let segment = self.resource_segment()?;
            if segment.text(self.source).is_some_and(|s| s.contains('/')) {
                return Err(failure(ErrorCode::InvalidResource, start, self.position));
            }
            count += 1;
            if count > if relative { 2 } else { 4 } {
                return Err(failure(ErrorCode::InvalidResource, start, self.position));
            }
            match self.peek() {
                Some('/') => {
                    self.advance();
                }
                None => return Ok(()),
                Some(c) if c.is_whitespace() => return Ok(()),
                _ => return Err(failure(ErrorCode::InvalidResource, start, self.position)),
            }
        }
    }
    fn symbol(&mut self) -> Result<Symbol, LanguageError> {
        let start = self.position;
        for (text, symbol) in [
            ("==", Symbol::EqualEqual),
            ("!=", Symbol::NotEqual),
            ("<=", Symbol::LessEqual),
            (">=", Symbol::GreaterEqual),
            ("&&", Symbol::AndAnd),
            ("||", Symbol::OrOr),
        ] {
            if self.rest().starts_with(text) {
                self.position += 2;
                return Ok(symbol);
            }
        }
        let symbol = match self.advance() {
            Some('{') => Symbol::LeftBrace,
            Some('}') => Symbol::RightBrace,
            Some('[') => Symbol::LeftBracket,
            Some(']') => Symbol::RightBracket,
            Some('(') => Symbol::LeftParen,
            Some(')') => Symbol::RightParen,
            Some(':') => Symbol::Colon,
            Some(',') => Symbol::Comma,
            Some('.') => Symbol::Dot,
            Some(';') => Symbol::Semicolon,
            Some('?') => Symbol::Question,
            Some('|') => Symbol::Pipe,
            Some('+') => Symbol::Plus,
            Some('-') => Symbol::Minus,
            Some('*') => Symbol::Star,
            Some('/') => Symbol::Slash,
            Some('%') => Symbol::Percent,
            Some('!') => Symbol::Bang,
            Some('<') => Symbol::Less,
            Some('>') => Symbol::Greater,
            _ => return Err(failure(ErrorCode::UnexpectedToken, start, self.position)),
        };
        Ok(symbol)
    }
    pub(crate) fn next(&mut self) -> Result<Token, LanguageError> {
        self.trivia()?;
        let start = self.position;
        self.token_start = start;
        let kind = match self.peek() {
            None => TokenKind::End,
            Some('@') => {
                self.resource()?;
                TokenKind::Resource
            }
            Some('`') => {
                self.quoted_identifier()?;
                TokenKind::QuotedIdentifier
            }
            Some(c) if name_start(c) => {
                while self.peek().is_some_and(name_continue) {
                    self.advance();
                }
                if self.position - start > 128 {
                    return Err(failure(ErrorCode::Limit, start, self.position));
                }
                TokenKind::Identifier
            }
            Some(c) if c.is_ascii_digit() => {
                self.number()?;
                TokenKind::Number
            }
            Some('$') => {
                self.advance();
                if !self.peek().is_some_and(name_start) {
                    return Err(failure(ErrorCode::InvalidParameter, start, self.position));
                }
                while self.peek().is_some_and(name_continue) {
                    self.advance();
                }
                if self.position - start > 129 {
                    return Err(failure(ErrorCode::Limit, start, self.position));
                }
                TokenKind::Parameter
            }
            Some('"') => {
                self.string()?;
                TokenKind::String
            }
            Some('\'') => return Err(failure(ErrorCode::InvalidString, start, start + 1)),
            _ => TokenKind::Symbol(self.symbol()?),
        };
        Ok(Token {
            kind,
            span: Span::at(start, self.position),
        })
    }
    fn number(&mut self) -> Result<(), LanguageError> {
        let start = self.position;
        while let Some(c) = self.peek() {
            self.tick()?;
            let exponent_sign = matches!(c, '+' | '-')
                && self
                    .source
                    .get(start..self.position)
                    .is_some_and(|s| s.ends_with(['e', 'E']));
            if c.is_ascii_alphanumeric() || c == '_' || c == '.' || exponent_sign {
                self.advance();
            } else {
                break;
            }
            if self.position - start > 128 {
                return Err(failure(ErrorCode::Limit, start, self.position));
            }
        }
        let raw = self
            .source
            .get(start..self.position)
            .ok_or_else(|| failure(ErrorCode::InvalidNumber, start, self.position))?;
        if let Err(error) = crate::parse_numeric(raw) {
            let negative = format!("-{raw}");
            if !matches!(
                crate::parse_numeric(&negative),
                Ok(crate::NumericLiteral::Integer(i64::MIN) | crate::NumericLiteral::Decimal(_))
            ) {
                return Err(failure(error.category(), start, self.position));
            }
        }
        Ok(())
    }
    fn string(&mut self) -> Result<(), LanguageError> {
        let start = self.position;
        self.advance();
        loop {
            self.tick()?;
            match self.advance() {
                Some('"') => {
                    let raw = self
                        .source
                        .get(start..self.position)
                        .ok_or_else(|| failure(ErrorCode::InvalidString, start, self.position))?;
                    crate::decode_string(raw)
                        .map_err(|e| failure(e.category(), start, self.position))?;
                    return Ok(());
                }
                Some('\\') => {
                    if self.advance().is_none() {
                        return Err(failure(ErrorCode::UnterminatedString, start, self.position));
                    }
                }
                Some(c) if c.is_control() => {
                    return Err(failure(ErrorCode::InvalidString, start, self.position));
                }
                Some(_) => (),
                None => return Err(failure(ErrorCode::UnterminatedString, start, self.position)),
            }
        }
    }
}
pub fn lex<'source>(
    source: &'source str,
    cancel: &CancellationToken,
) -> Result<Lexed<'source>, LanguageError> {
    let mut scanner = Scanner::new(source, cancel)?;
    let mut tokens = Vec::new();
    loop {
        let token = scanner.next()?;
        if tokens.len() >= MAXIMUM_TOKENS {
            return Err(LanguageError::new(ErrorCode::Limit, token.span));
        }
        tokens.try_reserve(1)?;
        tokens.push(token);
        if token.kind == TokenKind::End {
            return Ok(Lexed { source, tokens });
        }
    }
}
