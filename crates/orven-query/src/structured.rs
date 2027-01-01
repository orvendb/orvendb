use crate::{
    BinaryOperator, BodyKind, ErrorCode, ExprArena, ExprId, ExprKind, FieldPath, Identifier,
    LanguageError, LanguageLimits, ObjectField, Operation, PathRoot, PathSegment, PureFunction,
    ResourcePath, SchemaAttribute, SchemaDeclaration, Script, Span, Statement, StatementBody,
    UnaryOperator,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use orven_document::ValueType;

pub struct StructuredRequest {
    pub nodes: Vec<StructuredNode>,
    pub statements: Vec<StructuredStatement>,
}
pub struct StructuredStatement {
    pub target: ResourcePath,
    pub operation: Operation,
    pub body: StructuredBody,
    pub using: Option<String>,
    pub alias: Option<String>,
}
pub enum StructuredBody {
    Expression(usize),
    Schema(StructuredSchema),
}
pub struct StructuredSchema {
    pub strict: bool,
    pub version: Option<usize>,
    pub if_version: Option<usize>,
    pub if_revision: Option<usize>,
    pub attributes: Vec<StructuredAttribute>,
}
pub struct StructuredAttribute {
    pub name: String,
    pub required: bool,
    pub nullable: bool,
    pub kind: ValueType,
    pub enumeration: Vec<usize>,
    pub default: Option<usize>,
    pub minimum: Option<usize>,
    pub maximum: Option<usize>,
}
pub struct StructuredField {
    pub name: String,
    pub value: usize,
}
pub struct StructuredAssignment {
    pub path: usize,
    pub value: usize,
}
pub enum StructuredSegment {
    Field(String),
    Index(u32),
}
pub enum StructuredNode {
    Literal(V),
    Parameter(String),
    Word(String),
    Path {
        root: PathRoot,
        segments: Vec<StructuredSegment>,
    },
    DurationMillis(u64),
    Array(Vec<usize>),
    Object(Vec<StructuredField>),
    Assignments(Vec<StructuredAssignment>),
    Group(usize),
    Unary {
        operator: UnaryOperator,
        operand: usize,
    },
    Binary {
        operator: BinaryOperator,
        left: usize,
        right: usize,
    },
    Call {
        function: PureFunction,
        argument: usize,
    },
}
struct Converter<'a> {
    arena: ExprArena,
    mapped: Vec<ExprId>,
    parents: Vec<u8>,
    cancel: &'a CancellationToken,
}
impl Script<'static> {
    pub fn from_structured(
        request: &StructuredRequest,
        limits: LanguageLimits,
        cancel: &CancellationToken,
    ) -> Result<Self, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let budget = crate::limits::Budget::new(0, limits)?;
        budget.token(zero())?;
        if request.nodes.len() > limits.maximum_nodes
            || request.statements.len() > limits.maximum_statements
        {
            return Err(LanguageError::new(ErrorCode::Limit, zero()));
        }
        let mut converter = Converter {
            arena: ExprArena::new(budget.clone()),
            mapped: Vec::new(),
            parents: Vec::new(),
            cancel,
        };
        budget.reserve(
            &mut converter.parents,
            request.nodes.len(),
            limits.maximum_nodes,
            zero(),
        )?;
        converter.parents.resize(request.nodes.len(), 0);
        for node in &request.nodes {
            crate::lexer::check_cancel(cancel, 0)?;
            budget.token(zero())?;
            let id = converter.node(node)?;
            budget.reserve(&mut converter.mapped, 1, limits.maximum_nodes, zero())?;
            converter.mapped.push(id);
        }
        let mut statements = Vec::new();
        for (index, input) in request.statements.iter().enumerate() {
            crate::lexer::check_cancel(cancel, 0)?;
            budget.statement(zero())?;
            let body = match &input.body {
                StructuredBody::Expression(root) => {
                    let root = converter.reference(*root)?;
                    StatementBody::Expression {
                        kind: body_kind(input.operation),
                        root,
                    }
                }
                StructuredBody::Schema(schema) => StatementBody::Schema {
                    declaration: converter.schema(schema)?,
                },
            };
            let using = input
                .using
                .as_deref()
                .map(|name| converter.word(name))
                .transpose()?;
            let alias = input
                .alias
                .as_deref()
                .map(|name| converter.word(name))
                .transpose()?;
            budget.charge(input.target.memory_bytes(), zero())?;
            let statement = Statement::structured(
                input.target.clone(),
                input.operation,
                body,
                using,
                alias,
                &converter.arena,
                cancel,
            )
            .map_err(|e| e.in_statement(index + 1))?;
            budget.reserve(&mut statements, 1, limits.maximum_statements, zero())?;
            statements.push(statement);
        }
        if converter.parents.iter().any(|count| *count != 1) {
            return Err(invalid());
        }
        Script::structured(converter.arena, statements, cancel)
    }
}
impl Converter<'_> {
    fn reference(&mut self, id: usize) -> Result<ExprId, LanguageError> {
        let mapped = self.mapped.get(id).copied().ok_or_else(invalid)?;
        let parents = self.parents.get_mut(id).ok_or_else(invalid)?;
        if *parents != 0 {
            return Err(invalid());
        }
        *parents = 1;
        self.arena.budget.token(zero())?;
        Ok(mapped)
    }
    fn word(&self, name: &str) -> Result<Identifier, LanguageError> {
        let mut chars = name.bytes();
        if name.len() > self.arena.budget.limits().maximum_name_bytes
            || !chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || matches!(name, "true" | "false" | "null" | "as" | "using")
        {
            return Err(invalid());
        }
        Ok(Identifier::word(self.arena.budget.copy(name, zero())?))
    }
    fn path(
        &mut self,
        root: PathRoot,
        segments: &[StructuredSegment],
    ) -> Result<ExprId, LanguageError> {
        if segments.is_empty() {
            return Err(invalid());
        }
        let mut result = Vec::new();
        for segment in segments {
            self.arena.budget.reserve(
                &mut result,
                1,
                self.arena.budget.limits().maximum_depth,
                zero(),
            )?;
            result.push(match segment {
                StructuredSegment::Field(name) => {
                    orven_document::check_field_name(name).map_err(|_| invalid())?;
                    if name.len() > self.arena.budget.limits().maximum_name_bytes {
                        return Err(invalid());
                    }
                    PathSegment::Field(Identifier::field(self.arena.budget.copy(name, zero())?))
                }
                StructuredSegment::Index(index) if *index < 65536 => PathSegment::Index(*index),
                _ => return Err(invalid()),
            });
        }
        if root == PathRoot::Metadata
            && !matches!(result.as_slice(),[PathSegment::Field(name)]if matches!(name.as_str(),"id"|"revision"|"VALID"|"valid"|"lifecycle"|"state"|"stateVersion"|"stateRevision"))
        {
            return Err(invalid());
        }
        self.arena.budget.depth(result.len(), zero())?;
        self.arena.push(
            ExprKind::Path(FieldPath {
                root,
                segments: result,
            }),
            zero(),
        )
    }
    fn literal(&mut self, value: &V) -> Result<ExprId, LanguageError> {
        crate::lexer::check_cancel(self.cancel, 0)?;
        let kind = match value {
            V::Array(values) => {
                let mut output = Vec::new();
                for value in values {
                    let child = self.literal(value)?;
                    self.arena.budget.reserve(
                        &mut output,
                        1,
                        self.arena.budget.limits().maximum_array_entries,
                        zero(),
                    )?;
                    output.push(child);
                }
                ExprKind::Array(output)
            }
            V::Object(fields) => {
                let mut output = Vec::new();
                for (name, value) in fields {
                    orven_document::check_field_name(name).map_err(|_| invalid())?;
                    if name.len() > self.arena.budget.limits().maximum_name_bytes {
                        return Err(invalid());
                    }
                    let name = self.arena.budget.copy(name, zero())?;
                    let value = self.literal(value)?;
                    self.arena.budget.reserve(
                        &mut output,
                        1,
                        self.arena.budget.limits().maximum_fields,
                        zero(),
                    )?;
                    output.push(ObjectField {
                        name,
                        span: zero(),
                        value,
                        assignment_path: None,
                    });
                }
                ExprKind::Object(output)
            }
            V::String(value) => {
                if value.len() > self.arena.budget.limits().maximum_string_bytes {
                    return Err(invalid());
                }
                ExprKind::Literal(V::String(self.arena.budget.copy(value, zero())?))
            }
            _ => {
                let footprint =
                    orven_document::measure_value(value, orven_document::ValueLimits::default())
                        .map_err(|_| invalid())?;
                self.arena
                    .budget
                    .charge(footprint.estimated_memory_bytes, zero())?;
                ExprKind::Literal(value.clone())
            }
        };
        self.arena.push(kind, zero())
    }
    fn node(&mut self, node: &StructuredNode) -> Result<ExprId, LanguageError> {
        let kind = match node {
            StructuredNode::Literal(value) => {
                orven_document::measure_value(value, orven_document::ValueLimits::default())
                    .map_err(|_| invalid())?;
                return self.literal(value);
            }
            StructuredNode::Parameter(name) => {
                if !crate::parameter::valid_name(
                    name,
                    self.arena.budget.limits().maximum_name_bytes,
                ) {
                    return Err(invalid());
                }
                ExprKind::Binding(self.arena.budget.copy(name, zero())?)
            }
            StructuredNode::Word(name) => {
                let name = self.word(name)?;
                let mut segments = Vec::new();
                self.arena.budget.reserve(&mut segments, 1, 1, zero())?;
                segments.push(PathSegment::Field(name));
                ExprKind::Path(FieldPath {
                    root: PathRoot::Document,
                    segments,
                })
            }
            StructuredNode::Path { root, segments } => return self.path(*root, segments),
            StructuredNode::DurationMillis(value)
                if *value > 0 && *value <= self.arena.budget.limits().maximum_duration_millis =>
            {
                ExprKind::DurationMillis(*value)
            }
            StructuredNode::DurationMillis(_) => return Err(invalid()),
            StructuredNode::Array(values) => {
                let mut children = Vec::new();
                for value in values {
                    let value = self.reference(*value)?;
                    self.arena.budget.reserve(
                        &mut children,
                        1,
                        self.arena.budget.limits().maximum_array_entries,
                        zero(),
                    )?;
                    children.push(value);
                }
                ExprKind::Array(children)
            }
            StructuredNode::Object(fields) => {
                let mut output: Vec<ObjectField> = Vec::new();
                for field in fields {
                    orven_document::check_field_name(&field.name).map_err(|_| invalid())?;
                    if field.name.len() > self.arena.budget.limits().maximum_name_bytes
                        || output.iter().any(|other| other.name == field.name)
                    {
                        return Err(invalid());
                    }
                    let value = self.reference(field.value)?;
                    self.arena.budget.reserve(
                        &mut output,
                        1,
                        self.arena.budget.limits().maximum_fields,
                        zero(),
                    )?;
                    output.push(ObjectField {
                        name: self.arena.budget.copy(&field.name, zero())?,
                        span: zero(),
                        value,
                        assignment_path: None,
                    });
                }
                ExprKind::Object(output)
            }
            StructuredNode::Assignments(assignments) => {
                let mut fields = Vec::new();
                for assignment in assignments {
                    let path = self.reference(assignment.path)?;
                    self.arena.field_path(path)?;
                    let value = self.reference(assignment.value)?;
                    self.arena.budget.reserve(
                        &mut fields,
                        1,
                        self.arena.budget.limits().maximum_fields.min(256),
                        zero(),
                    )?;
                    fields.push(ObjectField {
                        name: String::new(),
                        span: zero(),
                        value,
                        assignment_path: Some(path),
                    });
                }
                ExprKind::Object(fields)
            }
            StructuredNode::Group(inner) => ExprKind::Group(self.reference(*inner)?),
            StructuredNode::Unary { operator, operand } => ExprKind::Unary {
                operator: *operator,
                operand: self.reference(*operand)?,
            },
            StructuredNode::Binary {
                operator,
                left,
                right,
            } => ExprKind::Binary {
                operator: *operator,
                left: self.reference(*left)?,
                right: self.reference(*right)?,
            },
            StructuredNode::Call { function, argument } => ExprKind::Call {
                function: *function,
                argument: self.reference(*argument)?,
            },
        };
        self.arena.push(kind, zero())
    }
    fn schema(&mut self, input: &StructuredSchema) -> Result<SchemaDeclaration, LanguageError> {
        self.arena.budget.node(1, zero())?;
        self.arena.budget.node(2, zero())?;
        let version = input.version.map(|id| self.reference(id)).transpose()?;
        let if_version = input.if_version.map(|id| self.reference(id)).transpose()?;
        let if_revision = input.if_revision.map(|id| self.reference(id)).transpose()?;
        let mut attributes = Vec::new();
        for field in &input.attributes {
            self.arena.budget.node(3, zero())?;
            let mut enumeration = Vec::new();
            for id in &field.enumeration {
                let id = self.reference(*id)?;
                self.arena.budget.reserve(
                    &mut enumeration,
                    1,
                    self.arena.budget.limits().maximum_array_entries,
                    zero(),
                )?;
                enumeration.push(id);
            }
            let default = field.default.map(|id| self.reference(id)).transpose()?;
            let minimum = field.minimum.map(|id| self.reference(id)).transpose()?;
            let maximum = field.maximum.map(|id| self.reference(id)).transpose()?;
            if default.is_some() || minimum.is_some() || maximum.is_some() {
                self.arena.budget.node(4, zero())?;
            }
            self.arena.budget.reserve(
                &mut attributes,
                1,
                self.arena.budget.limits().maximum_fields.min(256),
                zero(),
            )?;
            attributes.push(SchemaAttribute {
                name: self.arena.budget.copy(&field.name, zero())?,
                span: zero(),
                required: field.required,
                nullable: field.nullable,
                kind: field.kind,
                enumeration,
                default,
                minimum,
                maximum,
            });
        }
        Ok(SchemaDeclaration {
            strict: input.strict,
            version,
            if_version,
            if_revision,
            attributes,
        })
    }
}
fn body_kind(operation: Operation) -> BodyKind {
    match operation {
        Operation::CollectionCreate | Operation::CollectionDrop => BodyKind::Collection,
        Operation::IndexCreate | Operation::IndexDrop | Operation::IndexRebuild => BodyKind::Index,
        Operation::DocumentRead | Operation::DocumentExplain => BodyKind::Read,
        Operation::TransactionBegin
        | Operation::TransactionCommit
        | Operation::TransactionRollback => BodyKind::Transaction,
        Operation::BranchCreate => BodyKind::Branch,
        _ => BodyKind::Document,
    }
}
fn invalid() -> LanguageError {
    LanguageError::new(ErrorCode::InvalidArgument, zero())
}
fn zero() -> Span {
    Span::at(0, 0)
}
