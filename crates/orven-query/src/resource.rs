use crate::{
    ErrorCode, LanguageError, TargetKind, Token, TokenKind,
    lexer::{Scanner, failure},
};
use orven_core::cancellation::CancellationToken;

#[derive(Clone, Eq, PartialEq)]
pub struct Identifier {
    value: String,
    quoted: bool,
}
impl Identifier {
    pub fn as_str(&self) -> &str {
        &self.value
    }
    pub fn is_quoted(&self) -> bool {
        self.quoted
    }
    pub(crate) fn memory_bytes(&self) -> usize {
        self.value.capacity()
    }
    pub fn decode(token: Token, source: &str) -> Result<Self, LanguageError> {
        let raw = token
            .text(source)
            .ok_or_else(|| LanguageError::new(ErrorCode::InvalidIdentifier, token.span()))?;
        let quoted = token.kind() == TokenKind::QuotedIdentifier;
        if !matches!(
            token.kind(),
            TokenKind::Identifier | TokenKind::QuotedIdentifier
        ) {
            return Err(LanguageError::new(
                ErrorCode::InvalidIdentifier,
                token.span(),
            ));
        }
        let mut value = String::new();
        value.try_reserve_exact(raw.len())?;
        if quoted {
            let inner = raw
                .strip_prefix('`')
                .and_then(|s| s.strip_suffix('`'))
                .ok_or_else(|| LanguageError::new(ErrorCode::InvalidIdentifier, token.span()))?;
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '`' && chars.next() != Some('`') {
                    return Err(LanguageError::new(
                        ErrorCode::InvalidIdentifier,
                        token.span(),
                    ));
                }
                if c.is_control() {
                    return Err(LanguageError::new(
                        ErrorCode::InvalidIdentifier,
                        token.span(),
                    ));
                }
                value.push(c);
            }
        } else {
            value.push_str(raw);
        }
        if value.is_empty() || value.len() > 128 {
            return Err(LanguageError::new(
                ErrorCode::InvalidIdentifier,
                token.span(),
            ));
        }
        Ok(Self { value, quoted })
    }
}
impl std::fmt::Debug for Identifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identifier")
            .field("quoted", &self.quoted)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, Eq, PartialEq)]
pub struct ResourcePath {
    segments: Vec<Identifier>,
    relative: bool,
}
impl ResourcePath {
    pub fn parse(source: &str, cancel: &CancellationToken) -> Result<Self, LanguageError> {
        let mut scanner = Scanner::new(source, cancel)?;
        let token = scanner.next()?;
        if token.kind() != TokenKind::Resource || scanner.position != source.len() {
            return Err(failure(ErrorCode::InvalidResource, 0, source.len()));
        }
        let relative = source.starts_with("@/");
        scanner.position = if relative { 2 } else { 1 };
        let mut segments = Vec::new();
        segments.try_reserve_exact(4)?;
        while scanner.position < source.len() {
            scanner.tick()?;
            let token = scanner.resource_segment()?;
            let segment = Identifier::decode(token, source)?;
            if segment.as_str().contains('/') {
                return Err(LanguageError::new(ErrorCode::InvalidResource, token.span()));
            }
            segments.push(segment);
            if scanner.peek() == Some('/') {
                scanner.advance();
            }
        }
        Ok(Self { segments, relative })
    }
    pub fn segments(&self) -> &[Identifier] {
        &self.segments
    }
    pub fn is_relative(&self) -> bool {
        self.relative
    }
    pub fn matches(&self, kind: TargetKind) -> bool {
        let required = match kind {
            TargetKind::Database => 0,
            TargetKind::Branch => 1,
            TargetKind::Collection => 2,
        };
        if self.relative {
            self.segments.len() == required
        } else {
            self.segments.len() == required + 1 || self.segments.len() == required + 2
        }
    }
    pub fn memory_bytes(&self) -> usize {
        self.segments.capacity() * size_of::<Identifier>()
            + self
                .segments
                .iter()
                .map(|s| s.value.capacity())
                .sum::<usize>()
    }
}
impl std::fmt::Debug for ResourcePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResourcePath")
            .field("segments", &self.segments.len())
            .field("relative", &self.relative)
            .finish()
    }
}
