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
    pub(crate) fn word(value: String) -> Self {
        Self {
            value,
            quoted: false,
        }
    }
    pub(crate) fn field(value: String) -> Self {
        Self {
            value,
            quoted: true,
        }
    }
    pub(crate) fn into_string(self) -> String {
        self.value
    }
    pub(crate) fn decode_in(
        token: Token,
        source: &str,
        budget: &crate::limits::Budget,
    ) -> Result<Self, LanguageError> {
        let raw = token
            .text(source)
            .ok_or_else(|| LanguageError::new(ErrorCode::InvalidIdentifier, token.span()))?;
        let maximum = if token.kind() == TokenKind::QuotedIdentifier {
            budget.limits().maximum_name_bytes * 2 + 2
        } else {
            budget.limits().maximum_name_bytes
        };
        if raw.len() > maximum {
            return Err(LanguageError::new(ErrorCode::Limit, token.span()));
        }
        budget.charge(raw.len(), token.span())?;
        let value = Self::decode(token, source)?;
        if value.as_str().len() > budget.limits().maximum_name_bytes {
            return Err(LanguageError::new(ErrorCode::Limit, token.span()));
        }
        if value.value.capacity() > raw.len() {
            budget.charge(value.value.capacity() - raw.len(), token.span())?;
        }
        Ok(value)
    }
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
            if !raw
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(LanguageError::new(
                    ErrorCode::InvalidIdentifier,
                    token.span(),
                ));
            }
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
        Self::parse_with_limits(source, crate::LanguageLimits::default(), cancel)
    }
    pub fn parse_with_limits(
        source: &str,
        limits: crate::LanguageLimits,
        cancel: &CancellationToken,
    ) -> Result<Self, LanguageError> {
        let budget = crate::limits::Budget::new(source.len(), limits)?;
        Self::parse_in(source, cancel, budget)
    }
    pub(crate) fn parse_in(
        source: &str,
        cancel: &CancellationToken,
        budget: crate::limits::Budget,
    ) -> Result<Self, LanguageError> {
        let mut scanner = Scanner::with_budget(source, cancel, budget.clone())?;
        let token = scanner.next()?;
        if token.kind() != TokenKind::Resource || scanner.position != source.len() {
            return Err(failure(ErrorCode::InvalidResource, 0, source.len()));
        }
        let relative = source.starts_with("@/");
        scanner.position = if relative { 2 } else { 1 };
        let mut segments = Vec::new();
        budget.reserve(&mut segments, 1, 4, token.span())?;
        while scanner.position < source.len() {
            scanner.tick()?;
            let token = scanner.resource_segment()?;
            let segment = Identifier::decode_in(token, source, &budget)?;
            if segment.as_str().contains('/') {
                return Err(LanguageError::new(ErrorCode::InvalidResource, token.span()));
            }
            budget.reserve(&mut segments, 1, 4, token.span())?;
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
