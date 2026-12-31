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
    Expression {
        kind: BodyKind,
        root: ExprId,
    },
    SchemaSyntax {
        tokens: Range<usize>,
        span: Span,
        declaration: crate::SchemaDeclaration,
    },
    Schema {
        declaration: crate::SchemaDeclaration,
    },
}
impl StatementBody {
    pub fn schema(&self) -> Option<&crate::SchemaDeclaration> {
        match self {
            Self::SchemaSyntax { declaration, .. } | Self::Schema { declaration } => {
                Some(declaration)
            }
            _ => None,
        }
    }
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
    transaction_handle: Option<crate::TransactionHandleId>,
    span: Span,
}
impl Statement {
    pub(crate) fn structured(
        target: ResourcePath,
        operation: Operation,
        body: StatementBody,
        using: Option<Identifier>,
        alias: Option<Identifier>,
        arena: &ExprArena,
        cancel: &CancellationToken,
    ) -> Result<Self, LanguageError> {
        let span = Span::at(0, 0);
        if !target.matches(operation.target_kind()) {
            return Err(LanguageError::new(ErrorCode::InvalidTarget, span));
        }
        if using.is_some() && !operation.allows_using()
            || alias.is_some() != (operation == Operation::TransactionBegin)
        {
            return Err(LanguageError::new(ErrorCode::InvalidClause, span));
        }
        if let Some(declaration) = body.schema() {
            if !matches!(operation, Operation::SchemaDefine | Operation::SchemaAlter) {
                return Err(LanguageError::new(ErrorCode::InvalidArgument, span));
            }
            declaration.validate(arena, operation, span, cancel)?;
        } else {
            if matches!(operation, Operation::SchemaDefine | Operation::SchemaAlter) {
                return Err(LanguageError::new(ErrorCode::InvalidArgument, span));
            }
            let root = body
                .expression()
                .ok_or_else(|| LanguageError::new(ErrorCode::InvalidArgument, span))?;
            if !(matches!(arena.syntax(root)?.kind(), ExprKind::Object(_))
                || operation == Operation::DocumentCreate && arena.binding(root)?)
            {
                return Err(arena.invalid(root));
            }
        }
        let parsed = crate::operations::describe(arena, operation, &body, cancel)?;
        Ok(Self {
            target,
            operation,
            using,
            alias,
            body,
            parsed,
            transaction_handle: None,
            span,
        })
    }
    pub fn transaction_handle(&self) -> Option<crate::TransactionHandleId> {
        self.transaction_handle.clone()
    }
    pub(crate) fn set_transaction_handle(&mut self, handle: Option<crate::TransactionHandleId>) {
        self.transaction_handle = handle;
    }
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
    transactions: Vec<crate::TransactionHandle>,
}
impl Script<'_> {
    pub(crate) fn structured(
        arena: ExprArena,
        mut statements: Vec<Statement>,
        cancel: &CancellationToken,
    ) -> Result<Script<'static>, LanguageError> {
        let transactions =
            crate::transaction_syntax::resolve_transactions(&mut statements, &arena, cancel)?;
        Ok(Script {
            source: "",
            tokens: Vec::new(),
            arena,
            statements,
            transactions,
        })
    }
    pub fn transactions(&self) -> &[crate::TransactionHandle] {
        &self.transactions
    }
    pub fn transaction(&self, id: crate::TransactionHandleId) -> Option<&crate::TransactionHandle> {
        self.transactions.iter().find(|handle| handle.id() == id)
    }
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
    let transactions =
        crate::transaction_syntax::resolve_transactions(&mut statements, &parser.arena, cancel)?;
    Ok(Script {
        source,
        tokens: parser.cursor.lexed.tokens,
        arena: parser.arena,
        statements,
        transactions,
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
            self.schema_declaration(operation)?
        } else {
            let root = if operation == Operation::DocumentUpdate {
                self.update_body()?
            } else {
                self.expression(0, 1)?
            };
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
        let parsed =
            crate::operations::describe(&self.arena, operation, &body, self.cursor.cancel)?;
        Ok(Statement {
            target,
            operation,
            using,
            alias,
            body,
            parsed,
            transaction_handle: None,
            span: Span::at(target_token.span().start(), end),
        })
    }
}
