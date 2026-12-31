use crate::{
    BinaryOperator, ErrorCode, LanguageError, NumericLiteral, Span, Symbol, TokenKind,
    UnaryOperator, cursor::Cursor,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExprId(pub(crate) usize);
pub enum ExprKind {
    Literal(DocumentValue),
    DurationMillis(u64),
    Path(crate::FieldPath),
    Binding(String),
    Array(Vec<ExprId>),
    Object(Vec<crate::ObjectField>),
    Call {
        function: crate::PureFunction,
        argument: ExprId,
    },
    Unary {
        operator: UnaryOperator,
        operand: ExprId,
    },
    Binary {
        operator: BinaryOperator,
        left: ExprId,
        right: ExprId,
    },
    Group(ExprId),
}
impl ExprKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Literal(_) => "literal",
            Self::DurationMillis(_) => "duration",
            Self::Path(_) => "path",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
            Self::Call { .. } => "call",
            Self::Binding(_) => "binding",
            Self::Unary { .. } => "unary",
            Self::Binary { .. } => "binary",
            Self::Group(_) => "group",
        }
    }
    fn heap_bytes(&self) -> usize {
        match self {
            Self::Literal(DocumentValue::String(v)) | Self::Binding(v) => v.capacity(),
            Self::Path(v) => v.memory_bytes(),
            Self::Array(v) => v.capacity() * size_of::<ExprId>(),
            Self::Object(v) => {
                v.capacity() * size_of::<crate::ObjectField>()
                    + v.iter().map(crate::ObjectField::heap_bytes).sum::<usize>()
            }
            _ => 0,
        }
    }
}
impl std::fmt::Debug for ExprKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExprKind")
            .field("kind", &self.label())
            .finish_non_exhaustive()
    }
}
pub struct ExprNode {
    pub(crate) kind: ExprKind,
    pub(crate) span: Span,
    depth: usize,
}
impl ExprNode {
    pub fn kind(&self) -> &ExprKind {
        &self.kind
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn depth(&self) -> usize {
        self.depth
    }
}
pub struct ExprArena {
    nodes: Vec<ExprNode>,
    bytes: usize,
    pub(crate) budget: crate::limits::Budget,
}
impl ExprArena {
    pub(crate) fn new(budget: crate::limits::Budget) -> Self {
        Self {
            nodes: Vec::new(),
            bytes: 0,
            budget,
        }
    }
    pub fn node(&self, id: ExprId) -> Option<&ExprNode> {
        self.nodes.get(id.0)
    }
    pub fn nodes(&self) -> &[ExprNode] {
        &self.nodes
    }
    pub fn usage(&self) -> crate::LanguageUsage {
        self.budget.usage()
    }
    pub fn accounted_bytes(&self) -> usize {
        self.bytes
    }
    pub(crate) fn push(&mut self, kind: ExprKind, span: Span) -> Result<ExprId, LanguageError> {
        let depth_of = |id| {
            self.node(id)
                .map(ExprNode::depth)
                .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, span))
        };
        let depth = match &kind {
            ExprKind::Unary { operand, .. } | ExprKind::Group(operand) => depth_of(*operand)? + 1,
            ExprKind::Binary { left, right, .. } => depth_of(*left)?.max(depth_of(*right)?) + 1,
            ExprKind::Call { argument, .. } => depth_of(*argument)? + 1,
            ExprKind::Array(values) => {
                values
                    .iter()
                    .try_fold(0usize, |d, id| depth_of(*id).map(|value| d.max(value)))?
                    + 1
            }
            ExprKind::Object(fields) => {
                fields.iter().try_fold(0usize, |d, field| {
                    depth_of(field.value()).map(|value| d.max(value))
                })? + 1
            }
            _ => 1,
        };
        let bytes = size_of::<ExprNode>() + kind.heap_bytes();
        self.budget.node(depth, span)?;
        self.budget
            .reserve(&mut self.nodes, 1, self.budget.limits().maximum_nodes, span)?;
        let id = ExprId(self.nodes.len());
        self.nodes.push(ExprNode { kind, span, depth });
        self.bytes += bytes;
        Ok(id)
    }
}
pub struct Expression {
    pub(crate) arena: ExprArena,
    pub(crate) root: ExprId,
}
impl Expression {
    pub fn arena(&self) -> &ExprArena {
        &self.arena
    }
    pub fn root(&self) -> ExprId {
        self.root
    }
}
pub fn parse_expression(
    source: &str,
    cancel: &CancellationToken,
) -> Result<Expression, LanguageError> {
    parse_expression_with_limits(source, crate::LanguageLimits::default(), cancel)
}
pub fn parse_expression_with_limits(
    source: &str,
    limits: crate::LanguageLimits,
    cancel: &CancellationToken,
) -> Result<Expression, LanguageError> {
    let mut parser = ExpressionParser::with_limits(source, limits, cancel)?;
    let root = parser.expression(0, 1)?;
    let token = parser.cursor.current()?;
    if token.kind() != TokenKind::End {
        return Err(LanguageError::new(ErrorCode::UnexpectedToken, token.span()));
    }
    Ok(Expression {
        arena: parser.arena,
        root,
    })
}
pub(crate) struct ExpressionParser<'source, 'cancel> {
    pub(crate) cursor: Cursor<'source, 'cancel>,
    pub(crate) arena: ExprArena,
}
impl<'source, 'cancel> ExpressionParser<'source, 'cancel> {
    pub(crate) fn with_limits(
        source: &'source str,
        limits: crate::LanguageLimits,
        cancel: &'cancel CancellationToken,
    ) -> Result<Self, LanguageError> {
        let cursor = Cursor::with_limits(source, limits, cancel)?;
        let arena = ExprArena::new(cursor.lexed.budget.clone());
        Ok(Self { cursor, arena })
    }
    pub(crate) fn expression(
        &mut self,
        minimum: u8,
        depth: usize,
    ) -> Result<ExprId, LanguageError> {
        let token = self.cursor.current()?;
        self.cursor.lexed.budget.depth(depth, token.span())?;
        let mut left = self.prefix(depth)?;
        loop {
            let token = self.cursor.current()?;
            let TokenKind::Symbol(symbol) = token.kind() else {
                break;
            };
            let Some(operator) = BinaryOperator::from_symbol(symbol) else {
                break;
            };
            let (left_power, right_power) = operator.binding_power();
            if left_power < minimum {
                break;
            }
            self.cursor.bump()?;
            let right = self.expression(right_power, depth + 1)?;
            let begin = self
                .arena
                .node(left)
                .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, token.span()))?
                .span
                .start();
            let end = self
                .arena
                .node(right)
                .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, token.span()))?
                .span
                .end();
            left = self.arena.push(
                ExprKind::Binary {
                    operator,
                    left,
                    right,
                },
                Span::at(begin, end),
            )?;
        }
        Ok(left)
    }
    fn prefix(&mut self, depth: usize) -> Result<ExprId, LanguageError> {
        let token = self.cursor.bump()?;
        let span = token.span();
        let kind = match token.kind() {
            TokenKind::Symbol(Symbol::LeftBracket) => return self.array(span, depth),
            TokenKind::Symbol(Symbol::LeftBrace) => return self.object(span, depth),
            TokenKind::Symbol(Symbol::LeftParen) => {
                let inner = self.expression(0, depth + 1)?;
                let end = self.cursor.expect(Symbol::RightParen)?;
                return self.arena.push(
                    ExprKind::Group(inner),
                    Span::at(span.start(), end.span().end()),
                );
            }
            TokenKind::Symbol(Symbol::Minus | Symbol::Plus | Symbol::Bang) => {
                if token.kind() == TokenKind::Symbol(Symbol::Minus)
                    && self.cursor.current()?.kind() == TokenKind::Number
                {
                    let number = self.cursor.bump()?;
                    let raw = format!("-{}", self.cursor.raw(number)?);
                    let joined = Span::at(span.start(), number.span().end());
                    let value = self.cursor.lexed.budget.numeric(&raw, joined)?;
                    return self.numeric(value, joined);
                }
                let operator = match token.kind() {
                    TokenKind::Symbol(Symbol::Minus) => UnaryOperator::Negate,
                    TokenKind::Symbol(Symbol::Plus) => UnaryOperator::Positive,
                    _ => UnaryOperator::Not,
                };
                let operand = self.expression(13, depth + 1)?;
                let end = self
                    .arena
                    .node(operand)
                    .ok_or_else(|| LanguageError::new(ErrorCode::UnexpectedToken, span))?
                    .span
                    .end();
                return self.arena.push(
                    ExprKind::Unary { operator, operand },
                    Span::at(span.start(), end),
                );
            }
            TokenKind::Number => {
                let value = self
                    .cursor
                    .lexed
                    .budget
                    .numeric(self.cursor.raw(token)?, span)?;
                return self.numeric(value, span);
            }
            TokenKind::String => ExprKind::Literal(DocumentValue::String(
                self.cursor
                    .lexed
                    .budget
                    .string(self.cursor.raw(token)?, span)?,
            )),
            TokenKind::Parameter => ExprKind::Binding(
                self.cursor.lexed.budget.copy(
                    self.cursor
                        .raw(token)?
                        .strip_prefix('$')
                        .ok_or_else(|| LanguageError::new(ErrorCode::InvalidParameter, span))?,
                    span,
                )?,
            ),
            TokenKind::Identifier | TokenKind::QuotedIdentifier => {
                match (token.kind(), self.cursor.raw(token)?) {
                    (TokenKind::Identifier, "true") => {
                        ExprKind::Literal(DocumentValue::Boolean(true))
                    }
                    (TokenKind::Identifier, "false") => {
                        ExprKind::Literal(DocumentValue::Boolean(false))
                    }
                    (TokenKind::Identifier, "null") => ExprKind::Literal(DocumentValue::Null),
                    _ => {
                        if token.kind() == TokenKind::Identifier
                            && self.cursor.current()?.kind() == TokenKind::Symbol(Symbol::LeftParen)
                        {
                            let name = self
                                .cursor
                                .lexed
                                .budget
                                .copy(self.cursor.raw(token)?, span)?;
                            return self.call(&name, span, depth);
                        }
                        return self.path(token);
                    }
                }
            }
            _ => return Err(LanguageError::new(ErrorCode::UnexpectedToken, span)),
        };
        self.arena.push(kind, span)
    }
    fn numeric(&mut self, value: NumericLiteral, span: Span) -> Result<ExprId, LanguageError> {
        let kind = match value {
            NumericLiteral::DurationMillis(millis) => ExprKind::DurationMillis(millis),
            _ => ExprKind::Literal(
                value
                    .document_value()
                    .ok_or_else(|| LanguageError::new(ErrorCode::InvalidNumber, span))?,
            ),
        };
        self.arena.push(kind, span)
    }
}
