use crate::{ErrorCode, Identifier, LanguageError, Lexed, Span, Symbol, Token, TokenKind, lex};
use orven_core::cancellation::CancellationToken;

pub(crate) struct Cursor<'source, 'cancel> {
    pub(crate) lexed: Lexed<'source>,
    pub(crate) position: usize,
    pub(crate) cancel: &'cancel CancellationToken,
}
impl<'source, 'cancel> Cursor<'source, 'cancel> {
    pub(crate) fn new(
        source: &'source str,
        cancel: &'cancel CancellationToken,
    ) -> Result<Self, LanguageError> {
        Ok(Self {
            lexed: lex(source, cancel)?,
            position: 0,
            cancel,
        })
    }
    pub(crate) fn current(&self) -> Result<Token, LanguageError> {
        self.lexed
            .tokens
            .get(self.position)
            .copied()
            .ok_or_else(|| {
                LanguageError::new(
                    ErrorCode::UnexpectedToken,
                    Span::at(self.lexed.source.len(), self.lexed.source.len()),
                )
            })
    }
    pub(crate) fn bump(&mut self) -> Result<Token, LanguageError> {
        let token = self.current()?;
        crate::lexer::check_cancel(self.cancel, token.span().start())?;
        if token.kind() != TokenKind::End {
            self.position += 1;
        }
        Ok(token)
    }
    pub(crate) fn eat(&mut self, symbol: Symbol) -> Result<bool, LanguageError> {
        if self.current()?.kind() == TokenKind::Symbol(symbol) {
            self.bump()?;
            return Ok(true);
        }
        Ok(false)
    }
    pub(crate) fn expect(&mut self, symbol: Symbol) -> Result<Token, LanguageError> {
        let token = self.current()?;
        if token.kind() != TokenKind::Symbol(symbol) {
            return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
        }
        self.bump()
    }
    pub(crate) fn raw(&self, token: Token) -> Result<&'source str, LanguageError> {
        token
            .text(self.lexed.source)
            .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, token.span()))
    }
    pub(crate) fn key(&mut self) -> Result<(String, Span), LanguageError> {
        let token = self.bump()?;
        let value = match token.kind() {
            TokenKind::String => crate::decode_string(self.raw(token)?)
                .map_err(|e| LanguageError::new(e.category(), token.span()))?,
            TokenKind::Identifier | TokenKind::QuotedIdentifier => {
                Identifier::decode(token, self.lexed.source)?
                    .as_str()
                    .to_owned()
            }
            _ => return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span())),
        };
        orven_document::check_field_name(&value)
            .map_err(|_| LanguageError::new(ErrorCode::InvalidIdentifier, token.span()))?;
        Ok((value, token.span()))
    }
}
