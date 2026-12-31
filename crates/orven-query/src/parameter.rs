use crate::{Lexed, Span, TokenKind};

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct NamedParameter<'source> {
    name: &'source str,
    span: Span,
}
impl<'source> NamedParameter<'source> {
    pub fn name(self) -> &'source str {
        self.name
    }
    pub fn span(self) -> Span {
        self.span
    }
}
impl std::fmt::Debug for NamedParameter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NamedParameter")
            .field("span", &self.span)
            .finish_non_exhaustive()
    }
}
impl<'source> Lexed<'source> {
    pub fn parameters(&self) -> impl Iterator<Item = NamedParameter<'source>> + '_ {
        self.tokens.iter().filter_map(|token| {
            if token.kind() != TokenKind::Parameter {
                return None;
            }
            Some(NamedParameter {
                name: token.text(self.source)?.strip_prefix('$')?,
                span: token.span(),
            })
        })
    }
}
