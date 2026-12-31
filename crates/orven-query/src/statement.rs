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
    parsed: crate::ParsedOperation,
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
    pub fn parsed(&self) -> &crate::ParsedOperation {
        &self.parsed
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
struct SchemaFrame {
    close: Symbol,
    fields: usize,
    entries: usize,
    next_entry: bool,
}
impl Script<'_> {
    pub fn source(&self) -> &str {
        self.source
    }
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }
    pub fn usage(&self) -> crate::LanguageUsage {
        self.arena.usage()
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
    parse_script_with_limits(source, crate::LanguageLimits::default(), cancel)
}
pub fn parse_script_with_limits<'source>(
    source: &'source str,
    limits: crate::LanguageLimits,
    cancel: &CancellationToken,
) -> Result<Script<'source>, LanguageError> {
    let mut parser = ExpressionParser::with_limits(source, limits, cancel)?;
    let mut statements = Vec::new();
    while parser.cursor.current()?.kind() != TokenKind::End {
        if statements.len() >= parser.cursor.lexed.limits().maximum_statements {
            return Err(LanguageError::new(
                ErrorCode::Limit,
                parser.cursor.current()?.span(),
            ));
        }
        parser
            .cursor
            .lexed
            .budget
            .statement(parser.cursor.current()?.span())?;
        let statement = parser
            .statement()
            .map_err(|error| error.in_statement(statements.len() + 1))?;
        parser.cursor.lexed.budget.reserve(
            &mut statements,
            1,
            parser.cursor.lexed.limits().maximum_statements,
            statement.span(),
        )?;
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
        Identifier::decode_in(token, self.cursor.lexed.source, &self.cursor.lexed.budget)
    }
    fn statement(&mut self) -> Result<Statement, LanguageError> {
        let target_token = self.cursor.bump()?;
        if target_token.kind() != TokenKind::Resource {
            return Err(LanguageError::new(
                ErrorCode::InvalidTarget,
                target_token.span(),
            ));
        }
        let target = ResourcePath::parse_in(
            self.cursor.raw(target_token)?,
            self.cursor.cancel,
            self.cursor.lexed.budget.clone(),
        )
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
        let parsed = crate::operations::describe(&self.arena, operation, &body)?;
        Ok(Statement {
            target,
            operation,
            using,
            alias,
            body,
            parsed,
            span: Span::at(target_token.span().start(), end),
        })
    }
    fn schema_syntax(&mut self) -> Result<StatementBody, LanguageError> {
        let start = self.cursor.position;
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        self.cursor.lexed.budget.node(1, opening.span())?;
        let mut stack = Vec::new();
        self.cursor.lexed.budget.reserve(
            &mut stack,
            1,
            self.cursor.lexed.limits().maximum_depth,
            opening.span(),
        )?;
        stack.push(SchemaFrame {
            close: Symbol::RightBrace,
            fields: 0,
            entries: 0,
            next_entry: true,
        });
        while let Some(expected) = stack.last().map(|frame| frame.close) {
            let token = self.cursor.bump()?;
            if let Some(frame) = stack.last_mut() {
                if frame.close == Symbol::RightBrace
                    && token.kind() == TokenKind::Symbol(Symbol::Colon)
                {
                    frame.fields += 1;
                    if frame.fields > self.cursor.lexed.limits().maximum_fields {
                        return Err(LanguageError::new(ErrorCode::Limit, token.span()));
                    }
                }
                if frame.close == Symbol::RightBracket {
                    if token.kind() == TokenKind::Symbol(Symbol::Comma) {
                        frame.next_entry = true;
                    } else if token.kind() != TokenKind::Symbol(Symbol::RightBracket)
                        && frame.next_entry
                    {
                        frame.entries += 1;
                        frame.next_entry = false;
                        if frame.entries > self.cursor.lexed.limits().maximum_array_entries {
                            return Err(LanguageError::new(ErrorCode::Limit, token.span()));
                        }
                    }
                }
            }
            match token.kind() {
                TokenKind::End => {
                    return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
                }
                TokenKind::Symbol(Symbol::LeftBrace | Symbol::LeftBracket | Symbol::LeftParen) => {
                    if stack.len() >= self.cursor.lexed.limits().maximum_depth {
                        return Err(LanguageError::new(ErrorCode::Limit, token.span()));
                    }
                    let close = match token.kind() {
                        TokenKind::Symbol(Symbol::LeftBrace) => Symbol::RightBrace,
                        TokenKind::Symbol(Symbol::LeftBracket) => Symbol::RightBracket,
                        _ => Symbol::RightParen,
                    };
                    self.cursor.lexed.budget.reserve(
                        &mut stack,
                        1,
                        self.cursor.lexed.limits().maximum_depth,
                        opening.span(),
                    )?;
                    self.cursor
                        .lexed
                        .budget
                        .depth(stack.len() + 1, token.span())?;
                    stack.push(SchemaFrame {
                        close,
                        fields: 0,
                        entries: 0,
                        next_entry: true,
                    });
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
