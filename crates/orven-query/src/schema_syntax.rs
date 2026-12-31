use crate::{
    ErrorCode, ExprId, ExprKind, LanguageError, Operation, Span, Symbol, TokenKind,
    expression::ExpressionParser,
};
use orven_core::value::DocumentValue;
use orven_document::ValueType;

pub struct SchemaDeclaration {
    pub strict: bool,
    pub version: Option<ExprId>,
    pub if_version: Option<ExprId>,
    pub if_revision: Option<ExprId>,
    pub attributes: Vec<SchemaAttribute>,
}
pub struct SchemaAttribute {
    pub name: String,
    pub span: Span,
    pub required: bool,
    pub nullable: bool,
    pub kind: ValueType,
    pub enumeration: Vec<ExprId>,
    pub default: Option<ExprId>,
    pub minimum: Option<ExprId>,
    pub maximum: Option<ExprId>,
}
impl ExpressionParser<'_, '_> {
    pub(crate) fn schema_declaration(
        &mut self,
        operation: Operation,
    ) -> Result<crate::StatementBody, LanguageError> {
        let start = self.cursor.position;
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        self.cursor.lexed.budget.node(1, opening.span())?;
        let mut declaration = SchemaDeclaration {
            strict: true,
            version: None,
            if_version: None,
            if_revision: None,
            attributes: Vec::new(),
        };
        let mut seen = 0u8;
        while self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            let (name, span) = self.cursor.key()?;
            let flag = match name.as_str() {
                "strict" => 1,
                "version" => 2,
                "ifVersion" => 4,
                "ifRevision" => 8,
                "attributes" => 16,
                _ => return Err(LanguageError::new(ErrorCode::InvalidArgument, span)),
            };
            if seen & flag != 0 {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
            }
            seen |= flag;
            if seen.count_ones() as usize > self.cursor.lexed.limits().maximum_fields {
                return Err(LanguageError::new(ErrorCode::Limit, span));
            }
            self.cursor.expect(Symbol::Colon)?;
            if flag == 16 {
                declaration.attributes = self.schema_attributes()?;
            } else {
                let value = self.expression(0, 2)?;
                match flag {
                    1 => declaration.strict = self.arena.boolean(value)?,
                    2 => {
                        self.arena.natural(value, true)?;
                        declaration.version = Some(value);
                    }
                    4 => {
                        self.arena.natural(value, true)?;
                        declaration.if_version = Some(value);
                    }
                    _ => {
                        self.arena.revision(value)?;
                        declaration.if_revision = Some(value);
                    }
                }
            }
            if !self.cursor.eat(Symbol::Comma)? {
                break;
            }
        }
        let end = self.cursor.expect(Symbol::RightBrace)?.span().end();
        if seen & 16 == 0 {
            return Err(LanguageError::new(
                ErrorCode::InvalidArgument,
                opening.span(),
            ));
        }
        declaration.validate(&self.arena, operation, opening.span(), self.cursor.cancel)?;
        Ok(crate::StatementBody::SchemaSyntax {
            tokens: start..self.cursor.position,
            span: Span::at(opening.span().start(), end),
            declaration,
        })
    }
    fn schema_attributes(&mut self) -> Result<Vec<SchemaAttribute>, LanguageError> {
        let opening = self.cursor.expect(Symbol::LeftBrace)?;
        self.cursor.lexed.budget.node(2, opening.span())?;
        let mut attributes: Vec<SchemaAttribute> = Vec::new();
        while self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            let (name, span) = self.cursor.key()?;
            if attributes.iter().any(|attribute| attribute.name == name) {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
            }
            let required = !self.cursor.eat(Symbol::Question)?;
            self.cursor.expect(Symbol::Colon)?;
            self.cursor.lexed.budget.node(3, span)?;
            let mut attribute = self.schema_type(name, span, required)?;
            if self.cursor.eat(Symbol::LeftBrace)? {
                self.schema_constraints(&mut attribute)?;
            }
            self.cursor.lexed.budget.reserve(
                &mut attributes,
                1,
                self.cursor.lexed.limits().maximum_fields.min(256),
                span,
            )?;
            attributes.push(attribute);
            if !self.cursor.eat(Symbol::Comma)? {
                break;
            }
        }
        self.cursor.expect(Symbol::RightBrace)?;
        Ok(attributes)
    }
    fn schema_type(
        &mut self,
        name: String,
        span: Span,
        required: bool,
    ) -> Result<SchemaAttribute, LanguageError> {
        let token = self.cursor.bump()?;
        let mut enumeration = Vec::new();
        let kind = if token.kind() == TokenKind::String {
            let value = self
                .cursor
                .lexed
                .budget
                .string(self.cursor.raw(token)?, token.span())?;
            let id = self.arena.push(
                ExprKind::Literal(DocumentValue::String(value)),
                token.span(),
            )?;
            self.cursor.lexed.budget.reserve(
                &mut enumeration,
                1,
                self.cursor.lexed.limits().maximum_array_entries,
                token.span(),
            )?;
            enumeration.push(id);
            ValueType::String
        } else if token.kind() == TokenKind::Identifier {
            ValueType::parse(self.cursor.raw(token)?)
                .map_err(|_| LanguageError::new(ErrorCode::InvalidSchemaType, token.span()))?
        } else {
            return Err(LanguageError::new(
                ErrorCode::InvalidSchemaType,
                token.span(),
            ));
        };
        let mut nullable = false;
        while self.cursor.eat(Symbol::Pipe)? {
            let token = self.cursor.bump()?;
            if token.kind() == TokenKind::Identifier
                && self.cursor.raw(token)? == "null"
                && !nullable
            {
                nullable = true;
            } else if token.kind() == TokenKind::String && !enumeration.is_empty() {
                let value = self
                    .cursor
                    .lexed
                    .budget
                    .string(self.cursor.raw(token)?, token.span())?;
                if enumeration
                    .iter()
                    .any(|id| self.arena.string_value(*id).is_ok_and(|s| s == value))
                {
                    return Err(LanguageError::new(ErrorCode::DuplicateKey, token.span()));
                }
                let id = self.arena.push(
                    ExprKind::Literal(DocumentValue::String(value)),
                    token.span(),
                )?;
                self.cursor.lexed.budget.reserve(
                    &mut enumeration,
                    1,
                    self.cursor.lexed.limits().maximum_array_entries,
                    token.span(),
                )?;
                enumeration.push(id);
            } else {
                return Err(LanguageError::new(
                    ErrorCode::InvalidSchemaType,
                    token.span(),
                ));
            }
        }
        Ok(SchemaAttribute {
            name,
            span,
            required,
            nullable,
            kind,
            enumeration,
            default: None,
            minimum: None,
            maximum: None,
        })
    }
    fn schema_constraints(&mut self, attribute: &mut SchemaAttribute) -> Result<(), LanguageError> {
        self.cursor.lexed.budget.node(4, attribute.span)?;
        let mut seen = 0u8;
        while self.cursor.current()?.kind() != TokenKind::Symbol(Symbol::RightBrace) {
            let (name, span) = self.cursor.key()?;
            let flag = match name.as_str() {
                "default" => 1,
                "min" => 2,
                "max" => 4,
                _ => return Err(LanguageError::new(ErrorCode::InvalidArgument, span)),
            };
            if seen & flag != 0 {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, span));
            }
            seen |= flag;
            if seen.count_ones() as usize > self.cursor.lexed.limits().maximum_fields {
                return Err(LanguageError::new(ErrorCode::Limit, span));
            }
            self.cursor.expect(Symbol::Colon)?;
            let value = self.expression(0, 5)?;
            self.arena
                .data_expression(value, false, self.cursor.cancel)?;
            if flag == 1 {
                attribute.default = Some(value);
            } else {
                let compatible = matches!(
                    (attribute.kind, self.arena.syntax(value)?.kind()),
                    (
                        ValueType::Integer,
                        ExprKind::Literal(DocumentValue::Integer(_))
                    ) | (
                        ValueType::Unsigned,
                        ExprKind::Literal(DocumentValue::Unsigned(_))
                    ) | (ValueType::Float, ExprKind::Literal(DocumentValue::Float(_)))
                        | (
                            ValueType::Decimal,
                            ExprKind::Literal(DocumentValue::Decimal(_))
                        )
                );
                if !compatible {
                    return Err(self.arena.invalid(value));
                }
                if flag == 2 {
                    attribute.minimum = Some(value);
                } else {
                    attribute.maximum = Some(value);
                }
            }
            if !self.cursor.eat(Symbol::Comma)? {
                break;
            }
        }
        self.cursor.expect(Symbol::RightBrace)?;
        Ok(())
    }
}

impl SchemaDeclaration {
    pub(crate) fn validate(
        &self,
        arena: &crate::ExprArena,
        operation: Operation,
        span: Span,
        cancel: &orven_core::cancellation::CancellationToken,
    ) -> Result<(), LanguageError> {
        if self.attributes.len() > arena.budget.limits().maximum_fields.min(256) {
            return Err(LanguageError::new(ErrorCode::Limit, span));
        }
        for (index, attribute) in self.attributes.iter().enumerate() {
            crate::lexer::check_cancel(cancel, span.start())?;
            orven_document::check_field_name(&attribute.name)
                .map_err(|_| LanguageError::new(ErrorCode::InvalidIdentifier, attribute.span))?;
            if attribute.name.len() > arena.budget.limits().maximum_name_bytes {
                return Err(LanguageError::new(ErrorCode::Limit, attribute.span));
            }
            if self
                .attributes
                .iter()
                .take(index)
                .any(|other| other.name == attribute.name)
            {
                return Err(LanguageError::new(ErrorCode::DuplicateKey, attribute.span));
            }
            if attribute.enumeration.len() > arena.budget.limits().maximum_array_entries {
                return Err(LanguageError::new(ErrorCode::Limit, attribute.span));
            }
            if !attribute.enumeration.is_empty() && attribute.kind != ValueType::String {
                return Err(LanguageError::new(
                    ErrorCode::InvalidSchemaType,
                    attribute.span,
                ));
            }
            for (index, id) in attribute.enumeration.iter().enumerate() {
                let value = arena.string_value(*id)?;
                if attribute
                    .enumeration
                    .iter()
                    .take(index)
                    .any(|other| arena.string_value(*other).is_ok_and(|other| other == value))
                {
                    return Err(LanguageError::new(ErrorCode::DuplicateKey, attribute.span));
                }
            }
            if let Some(id) = attribute.default {
                arena.data_expression(id, false, cancel)?;
            }
            for id in [attribute.minimum, attribute.maximum].into_iter().flatten() {
                if !matches!(
                    attribute.kind,
                    ValueType::Integer
                        | ValueType::Unsigned
                        | ValueType::Float
                        | ValueType::Decimal
                ) {
                    return Err(arena.invalid(id));
                }
                let crate::ExprKind::Literal(value) = arena.syntax(id)?.kind() else {
                    return Err(arena.invalid(id));
                };
                if value.kind() != attribute.kind.label() {
                    return Err(arena.invalid(id));
                }
            }
        }
        if let Some(id) = self.version {
            arena.natural(id, true)?;
        }
        if let Some(id) = self.if_version {
            arena.natural(id, true)?;
        }
        if let Some(id) = self.if_revision {
            arena.revision(id)?;
        }
        if operation == Operation::SchemaDefine {
            if self.if_version.is_some() || self.if_revision.is_some() {
                return Err(LanguageError::new(ErrorCode::InvalidArgument, span));
            }
            if let Some(id) = self.version
                && arena.natural(id, true)?.is_some_and(|n| n != 1)
            {
                return Err(arena.invalid(id));
            }
        } else {
            let previous = self
                .if_version
                .ok_or_else(|| LanguageError::new(ErrorCode::InvalidArgument, span))?;
            let next = self
                .version
                .ok_or_else(|| LanguageError::new(ErrorCode::InvalidArgument, span))?;
            if let (Some(previous), Some(next_value)) =
                (arena.natural(previous, true)?, arena.natural(next, true)?)
                && next_value <= previous
            {
                return Err(arena.invalid(next));
            }
        }
        Ok(())
    }
}
