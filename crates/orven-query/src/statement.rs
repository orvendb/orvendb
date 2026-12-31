use crate::{
    ErrorCode, ExprArena, ExprId, ExprKind, Identifier, LanguageError, Operation, ResourcePath,
    Span, Symbol, Token, TokenKind, expression::ExpressionParser,
};
use orven_core::cancellation::CancellationToken;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyKind {
    Collection,
    Index,
    Document,
    Read,
    Transaction,
    Branch,
}
pub enum StatementBody {
    Expression { kind: BodyKind, root: ExprId },
    SchemaSyntax { tokens: Range<usize>, span: Span },
}
impl StatementBody {
    pub fn expression(&self) -> Option<ExprId> {
        match self {
            Self::Expression { root, .. } => Some(*root),
            _ => None,
        }
    }
}
pub struct Statement {
    target: ResourcePath,
    operation: Operation,
    using: Option<Identifier>,
    alias: Option<Identifier>,
    body: StatementBody,
    span: Span,
}
impl Statement {
    pub fn target(&self) -> &ResourcePath {
        &self.target
    }
    pub fn operation(&self) -> Operation {
        self.operation
    }
    pub fn using(&self) -> Option<&Identifier> {
        self.using.as_ref()
    }
    pub fn alias(&self) -> Option<&Identifier> {
        self.alias.as_ref()
    }
    pub fn body(&self) -> &StatementBody {
        &self.body
    }
    pub fn span(&self) -> Span {
        self.span
    }
}
pub struct Script<'source> {
    source: &'source str,
    tokens: Vec<Token>,
    arena: ExprArena,
    statements: Vec<Statement>,
}
impl Script<'_> {
    pub fn source(&self) -> &str {
        self.source
    }
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }
    pub fn arena(&self) -> &ExprArena {
        &self.arena
    }
    pub fn statements(&self) -> &[Statement] {
        &self.statements
    }
    pub fn schema_tokens(&self, statement: &Statement) -> Option<&[Token]> {
        match statement.body() {
            StatementBody::SchemaSyntax { tokens, .. } => self.tokens.get(tokens.clone()),
            _ => None,
        }
    }
}
pub fn parse_script<'source>(
    source: &'source str,
    cancel: &CancellationToken,
) -> Result<Script<'source>, LanguageError> {
    let mut parser = ExpressionParser::new(source, cancel)?;
    let mut statements = Vec::new();
    while parser.cursor.current()?.kind() != TokenKind::End {
        if statements.len() >= 1024 {
            return Err(LanguageError::new(
                ErrorCode::Limit,
                parser.cursor.current()?.span(),
            ));
        }
        let statement = parser
            .statement()
            .map_err(|error| error.in_statement(statements.len() + 1))?;
        statements.try_reserve(1)?;
        statements.push(statement);
        parser.cursor.eat(Symbol::Semicolon)?;
        let token = parser.cursor.current()?;
        if !matches!(token.kind(), TokenKind::Resource | TokenKind::End) {
            return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
        }
    }
    Ok(Script {
        source,
        tokens: parser.cursor.lexed.tokens,
        arena: parser.arena,
        statements,
    })
}
impl ExpressionParser<'_, '_> {
    fn word(&mut self) -> Result<Token, LanguageError> {
        let token = self.cursor.bump()?;
        if token.kind() != TokenKind::Identifier {
            return Err(LanguageError::new(
                ErrorCode::InvalidIdentifier,
                token.span(),
            ));
        }
        Ok(token)
    }
    fn is_word(&self, word: &str) -> Result<bool, LanguageError> {
        let token = self.cursor.current()?;
        Ok(token.kind() == TokenKind::Identifier && self.cursor.raw(token)? == word)
    }
    fn handle(&mut self) -> Result<Identifier, LanguageError> {
        let token = self.word()?;
        if matches!(
            self.cursor.raw(token)?,
            "as" | "using" | "true" | "false" | "null"
        ) {
            return Err(LanguageError::new(ErrorCode::InvalidClause, token.span()));
        }
        Identifier::decode(token, self.cursor.lexed.source)
    }
    fn statement(&mut self) -> Result<Statement, LanguageError> {
        let target_token = self.cursor.bump()?;
        if target_token.kind() != TokenKind::Resource {
            return Err(LanguageError::new(
                ErrorCode::InvalidTarget,
                target_token.span(),
            ));
        }
        let target = ResourcePath::parse(self.cursor.raw(target_token)?, self.cursor.cancel)
            .map_err(|error| {
                LanguageError::new(
                    error.category(),
                    Span::at(
                        target_token.span().start() + error.span().start(),
                        target_token.span().start() + error.span().end(),
                    ),
                )
            })?;
        let family = self.word()?;
        self.cursor.expect(Symbol::Dot)?;
        let method = self.word()?;
        let operation_span = Span::at(family.span().start(), method.span().end());
        let operation = Operation::parse(&format!(
            "{}.{}",
            self.cursor.raw(family)?,
            self.cursor.raw(method)?
        ))
        .ok_or_else(|| LanguageError::new(ErrorCode::UnknownOperation, operation_span))?;
        if !target.matches(operation.target_kind()) {
            return Err(LanguageError::new(
                ErrorCode::InvalidTarget,
                target_token.span(),
            ));
        }
        let using = if self.is_word("using")? {
            let clause = self.cursor.bump()?;
            if !operation.allows_using() {
                return Err(LanguageError::new(ErrorCode::InvalidClause, clause.span()));
            }
            Some(self.handle()?)
        } else {
            None
        };
        let body = if matches!(operation, Operation::SchemaDefine | Operation::SchemaAlter) {
            self.schema_syntax()?
        } else {
            let root = self.expression(0, 1)?;
            let node = self
                .arena
                .node(root)
                .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, operation_span))?;
            if !(matches!(node.kind(), ExprKind::Object(_))
                || operation == Operation::DocumentCreate
                    && matches!(node.kind(), ExprKind::Binding(_)))
            {
                return Err(LanguageError::new(ErrorCode::UnexpectedToken, node.span()));
            }
            let kind = match operation {
                Operation::CollectionCreate | Operation::CollectionDrop => BodyKind::Collection,
                Operation::IndexCreate | Operation::IndexDrop | Operation::IndexRebuild => {
                    BodyKind::Index
                }
                Operation::DocumentRead | Operation::DocumentExplain => BodyKind::Read,
                Operation::TransactionBegin
                | Operation::TransactionCommit
                | Operation::TransactionRollback => BodyKind::Transaction,
                Operation::BranchCreate => BodyKind::Branch,
                _ => BodyKind::Document,
            };
            StatementBody::Expression { kind, root }
        };
        let alias = if self.is_word("as")? {
            let clause = self.cursor.bump()?;
            if operation != Operation::TransactionBegin {
                return Err(LanguageError::new(ErrorCode::InvalidClause, clause.span()));
            }
            Some(self.handle()?)
        } else {
            None
        };
        if operation == Operation::TransactionBegin && alias.is_none() {
            return Err(LanguageError::new(ErrorCode::InvalidClause, operation_span));
        }
        let end = self
            .cursor
            .lexed
            .tokens
            .get(self.cursor.position.saturating_sub(1))
            .map_or(operation_span.end(), |t| t.span().end());
        Ok(Statement {
            target,
            operation,
            using,
            alias,
            body,
            span: Span::at(target_token.span().start(), end),
        })
    }
    fn schema_syntax(&mut self) -> Result<StatementBody, LanguageError> {
        let start = self.cursor.position;
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        let mut stack = Vec::new();
        stack.try_reserve(1)?;
        stack.push(Symbol::RightBrace);
        while let Some(expected) = stack.last().copied() {
            let token = self.cursor.bump()?;
            match token.kind() {
                TokenKind::End => {
                    return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
                }
                TokenKind::Symbol(Symbol::LeftBrace | Symbol::LeftBracket | Symbol::LeftParen) => {
                    if stack.len() >= 64 {
                        return Err(LanguageError::new(ErrorCode::Limit, token.span()));
                    }
                    let close = match token.kind() {
                        TokenKind::Symbol(Symbol::LeftBrace) => Symbol::RightBrace,
                        TokenKind::Symbol(Symbol::LeftBracket) => Symbol::RightBracket,
                        _ => Symbol::RightParen,
                    };
                    stack.try_reserve(1)?;
                    stack.push(close);
                }
                TokenKind::Symbol(
                    Symbol::RightBrace | Symbol::RightBracket | Symbol::RightParen,
                ) => {
                    if token.kind() != TokenKind::Symbol(expected) {
                        return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
                    }
                    stack.pop();
                    if stack.is_empty() {
                        return Ok(StatementBody::SchemaSyntax {
                            tokens: start..self.cursor.position,
                            span: Span::at(opening.span().start(), token.span().end()),
                        });
                    }
                }
                _ => (),
            }
        }
        Err(LanguageError::new(
            ErrorCode::UnexpectedToken,
            opening.span(),
        ))
    }
}
