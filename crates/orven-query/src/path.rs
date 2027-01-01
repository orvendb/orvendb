use crate::{
    ErrorCode, ExprId, ExprKind, Identifier, LanguageError, Span, Symbol, Token, TokenKind,
    expression::ExpressionParser,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathRoot {
    Document,
    Metadata,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PathSegment {
    Field(Identifier),
    Index(u32),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FieldPath {
    pub(crate) root: PathRoot,
    pub(crate) segments: Vec<PathSegment>,
}
impl FieldPath {
    pub fn root(&self) -> PathRoot {
        self.root
    }
    pub fn segments(&self) -> &[PathSegment] {
        &self.segments
    }
    pub(crate) fn memory_bytes(&self) -> usize {
        self.segments.capacity() * size_of::<PathSegment>()
            + self
                .segments
                .iter()
                .map(|s| match s {
                    PathSegment::Field(name) => name.memory_bytes(),
                    _ => 0,
                })
                .sum::<usize>()
    }
}
impl ExpressionParser<'_, '_> {
    pub(crate) fn path(&mut self, first: Token) -> Result<ExprId, LanguageError> {
        let first_name =
            Identifier::decode_in(first, self.cursor.lexed.source, &self.cursor.lexed.budget)?;
        let special = if first_name.is_quoted() {
            ""
        } else {
            first_name.as_str()
        };
        let special_valid = special == "VALID";
        let special_meta = special == "meta";
        let special_data = special == "data";
        let mut segments = Vec::new();
        self.cursor.lexed.budget.reserve(
            &mut segments,
            1,
            self.cursor.lexed.limits().maximum_depth,
            first.span(),
        )?;
        segments.push(PathSegment::Field(first_name));
        let mut end = first.span().end();
        loop {
            let segment = if self.cursor.eat(Symbol::Dot)? {
                let token = self.cursor.bump()?;
                if !matches!(
                    token.kind(),
                    TokenKind::Identifier | TokenKind::QuotedIdentifier
                ) {
                    return Err(LanguageError::new(
                        ErrorCode::InvalidIdentifier,
                        token.span(),
                    ));
                }
                end = token.span().end();
                PathSegment::Field(Identifier::decode_in(
                    token,
                    self.cursor.lexed.source,
                    &self.cursor.lexed.budget,
                )?)
            } else if self.cursor.eat(Symbol::LeftBracket)? {
                let token = self.cursor.bump()?;
                if token.kind() != TokenKind::Number {
                    return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
                }
                let index = self
                    .cursor
                    .raw(token)?
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n < 65536)
                    .ok_or_else(|| LanguageError::new(ErrorCode::Limit, token.span()))?;
                end = self.cursor.expect(Symbol::RightBracket)?.span().end();
                PathSegment::Index(index)
            } else {
                break;
            };
            if segments.len() >= self.cursor.lexed.limits().maximum_depth {
                return Err(LanguageError::new(
                    ErrorCode::Limit,
                    Span::at(first.span().start(), end),
                ));
            }
            self.cursor.lexed.budget.reserve(
                &mut segments,
                1,
                self.cursor.lexed.limits().maximum_depth,
                first.span(),
            )?;
            segments.push(segment);
            self.cursor
                .lexed
                .budget
                .depth(segments.len(), first.span())?;
        }
        let root = if special_valid && segments.len() == 1 {
            PathRoot::Metadata
        } else if special_meta && segments.len() > 1 {
            if !matches!(segments.get(1), Some(PathSegment::Field(name)) if matches!(name.as_str(), "id" | "revision" | "valid" | "lifecycle" | "state" | "stateVersion" | "stateRevision"))
            {
                return Err(LanguageError::new(
                    ErrorCode::InvalidIdentifier,
                    Span::at(first.span().start(), end),
                ));
            }
            segments.remove(0);
            PathRoot::Metadata
        } else {
            if special_data && segments.len() > 1 {
                segments.remove(0);
            }
            PathRoot::Document
        };
        self.arena.push(
            ExprKind::Path(FieldPath { root, segments }),
            Span::at(first.span().start(), end),
        )
    }
}
