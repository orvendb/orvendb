use crate::{
    BoundScript, ErrorCode, ExecutionError, ExprId, ExprKind, FieldPath, ParsedOperation as P,
    PathRoot, PathSegment, PinnedCatalog, Projection, SortPath, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue as V};
use orven_document::ValueType;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResultType {
    Rows,
    Aggregate,
    GroupedAggregate,
    Mutation,
    Catalog,
    Branch,
    Explain,
    Transaction,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InferredType {
    pub kind: Option<ValueType>,
    pub nullable: bool,
    pub may_be_missing: bool,
}
pub struct OutputField {
    pub name: String,
    pub value: InferredType,
}
pub struct OperationTypes {
    pub result: ResultType,
    pub fields: Vec<OutputField>,
    pub open_fields: bool,
    pub requires_runtime_checks: bool,
}
impl<R: PageReader + ?Sized> PinnedCatalog<'_, '_, R> {
    pub(crate) fn path_type(
        &self,
        path: &FieldPath,
        length: usize,
    ) -> Result<InferredType, ExecutionError> {
        if length == 0 || length > path.segments().len() {
            return Err(failure(ErrorCode::TypeMismatch));
        }
        if path.root() == PathRoot::Metadata {
            if length != 1 {
                return Err(failure(ErrorCode::TypeMismatch));
            }
            return Ok(InferredType {
                kind: Some(crate::lifecycle_context::metadata_type(path)),
                nullable: matches!(path.segments().first(),Some(PathSegment::Field(name)) if matches!(name.as_str(),"state"|"stateVersion"|"stateRevision")),
                may_be_missing: false,
            });
        }
        let Some(PathSegment::Field(name)) = path.segments().first() else {
            return Err(failure(ErrorCode::TypeMismatch));
        };
        let rule = self
            .schema()
            .and_then(|schema| schema.definition().fields().get(name.as_str()));
        if let Some(rule) = rule {
            if length > 1 {
                let valid = matches!(
                    (rule.kind, path.segments().get(1)),
                    (ValueType::Object, Some(PathSegment::Field(_)))
                        | (ValueType::Array, Some(PathSegment::Index(_)))
                        | (ValueType::Any, _)
                );
                if !valid {
                    return Err(failure(ErrorCode::TypeMismatch));
                }
                return Ok(InferredType {
                    kind: None,
                    nullable: true,
                    may_be_missing: true,
                });
            }
            Ok(InferredType {
                kind: if rule.kind == ValueType::Any {
                    None
                } else {
                    Some(rule.kind)
                },
                nullable: rule.nullable,
                may_be_missing: !rule.required
                    || self
                        .schema()
                        .is_some_and(|s| s.identity().version().get() > 1),
            })
        } else if self
            .schema()
            .is_some_and(|schema| !schema.definition().allows_unknown())
        {
            Err(failure(ErrorCode::TypeMismatch))
        } else {
            Ok(InferredType {
                kind: None,
                nullable: true,
                may_be_missing: true,
            })
        }
    }
}
impl BoundScript<'_, '_> {
    fn typed_expression<R: PageReader + ?Sized>(
        &self,
        id: ExprId,
        catalog: &PinnedCatalog<'_, '_, R>,
        pending: &mut bool,
        cancel: &CancellationToken,
    ) -> Result<Option<ValueType>, ExecutionError> {
        self.check_paths(id, catalog, pending, cancel)?;
        Ok(self.infer_kind(id, catalog.statement(), catalog, pending, cancel)?)
    }
    fn check_paths<R: PageReader + ?Sized>(
        &self,
        id: ExprId,
        catalog: &PinnedCatalog<'_, '_, R>,
        pending: &mut bool,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        let node = self.script.arena().syntax(id)?;
        crate::lexer::check_cancel(cancel, node.span().start())?;
        match node.kind() {
            ExprKind::Path(path) => {
                let kind = catalog.path_type(path, path.segments().len())?;
                *pending |= kind.kind.is_none();
            }
            ExprKind::Group(inner)
            | ExprKind::Unary { operand: inner, .. }
            | ExprKind::Call {
                argument: inner, ..
            } => self.check_paths(*inner, catalog, pending, cancel)?,
            ExprKind::Binary { left, right, .. } => {
                self.check_paths(*left, catalog, pending, cancel)?;
                self.check_paths(*right, catalog, pending, cancel)?;
            }
            ExprKind::Array(values) => {
                for id in values {
                    self.check_paths(*id, catalog, pending, cancel)?;
                }
            }
            ExprKind::Object(fields) => {
                for field in fields {
                    self.check_paths(field.value(), catalog, pending, cancel)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn creation_types<R: PageReader + ?Sized>(
        &self,
        id: ExprId,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<(), ExecutionError> {
        let Some(schema) = catalog.schema() else {
            return Ok(());
        };
        let definition = schema.definition();
        let fields = match self.script.arena().syntax(id)?.kind() {
            ExprKind::Object(fields) => Some(fields.as_slice()),
            _ => None,
        };
        let bound = if fields.is_none() {
            let V::Object(values) = self.value(id)? else {
                return Err(self.bad(id).into());
            };
            Some(values)
        } else {
            None
        };
        for (name, rule) in definition.fields() {
            let expression = fields.and_then(|fields| {
                fields
                    .iter()
                    .find(|field| field.name() == name)
                    .map(|field| field.value())
            });
            let value = bound.and_then(|values| values.get(name));
            if expression.is_none()
                && value.is_none()
                && rule.required
                && rule.default.is_none()
                && rule.computed.is_none()
            {
                return Err(self.bad(id).into());
            }
            if let Some(value) = value
                && !rule.accepts(value)
            {
                return Err(self.bad(id).into());
            }
            if let Some(expression) = expression {
                match self.script.arena().syntax(expression)?.kind() {
                    ExprKind::Literal(_) | ExprKind::Binding(_)
                        if !rule.accepts(self.value(expression)?) =>
                    {
                        return Err(self.bad(expression).into());
                    }
                    ExprKind::Array(_)
                        if !matches!(rule.kind, ValueType::Array | ValueType::Any) =>
                    {
                        return Err(self.bad(expression).into());
                    }
                    ExprKind::Object(_)
                        if !matches!(rule.kind, ValueType::Object | ValueType::Any) =>
                    {
                        return Err(self.bad(expression).into());
                    }
                    _ => {}
                }
            }
        }
        if !definition.allows_unknown() {
            if let Some(fields) = fields
                && fields
                    .iter()
                    .any(|field| !definition.fields().contains_key(field.name()))
            {
                return Err(self.bad(id).into());
            }
            if let Some(values) = bound
                && values
                    .keys()
                    .any(|name| !definition.fields().contains_key(name))
            {
                return Err(self.bad(id).into());
            }
        }
        Ok(())
    }
    pub fn operation_types<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<OperationTypes, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        let statement = self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let mut result = OperationTypes {
            result: ResultType::Catalog,
            fields: Vec::new(),
            open_fields: false,
            requires_runtime_checks: false,
        };
        let mut pending = false;
        match statement.parsed() {
            P::DocumentRead(read) | P::DocumentExplain(read) => {
                result.result = if matches!(statement.parsed(), P::DocumentExplain(_)) {
                    ResultType::Explain
                } else {
                    ResultType::Rows
                };
                if let Some(filter) = read.filter {
                    let kind =
                        self.typed_expression(filter.root(), catalog, &mut pending, cancel)?;
                    self.boolean_kind(kind, filter.root())?;
                }
                match &read.projection {
                    Projection::All => {
                        result.open_fields = catalog
                            .schema()
                            .is_none_or(|schema| schema.definition().allows_unknown());
                        if let Some(schema) = catalog.schema() {
                            for (name, rule) in schema.definition().fields() {
                                self.script.arena().budget.reserve(
                                    &mut result.fields,
                                    1,
                                    1024,
                                    statement.span(),
                                )?;
                                result.fields.push(OutputField {
                                    name: self
                                        .script
                                        .arena()
                                        .budget
                                        .copy(name, statement.span())?,
                                    value: InferredType {
                                        kind: if rule.kind == ValueType::Any {
                                            None
                                        } else {
                                            Some(rule.kind)
                                        },
                                        nullable: rule.nullable,
                                        may_be_missing: !rule.required
                                            || schema.identity().version().get() > 1,
                                    },
                                });
                            }
                        }
                    }
                    Projection::Fields(fields) => {
                        for field in fields {
                            let path = self.script.arena().field_path(field.path)?;
                            let value = catalog.path_type(path, path.segments().len())?;
                            pending |= value.kind.is_none();
                            self.script.arena().budget.reserve(
                                &mut result.fields,
                                1,
                                1024,
                                statement.span(),
                            )?;
                            result.fields.push(OutputField {
                                name: self
                                    .script
                                    .arena()
                                    .budget
                                    .copy(&field.output, statement.span())?,
                                value,
                            });
                        }
                    }
                }
                for key in &read.ordering {
                    if let SortPath::Field {
                        expression,
                        segments,
                    } = key.path
                    {
                        let ExprKind::Path(path) = self.script.arena().syntax(expression)?.kind()
                        else {
                            return Err(self.bad(expression).into());
                        };
                        let kind = catalog.path_type(path, segments)?.kind;
                        if kind.is_some_and(|kind| {
                            matches!(kind, ValueType::Array | ValueType::Object)
                        }) {
                            return Err(self.bad(expression).into());
                        }
                        pending |= kind.is_none();
                    }
                }
                for key in &read.group_by {
                    let kind =
                        self.typed_expression(key.expression, catalog, &mut pending, cancel)?;
                    if kind.is_some_and(|k| matches!(k, ValueType::Array | ValueType::Object)) {
                        return Err(self.bad(key.expression).into());
                    }
                }
                if !read.aggregates.is_empty() {
                    if !matches!(statement.parsed(), P::DocumentExplain(_)) {
                        result.result = ResultType::Aggregate;
                    }
                    result.fields.clear();
                    result.open_fields = false;
                    for spec in &read.aggregates {
                        let input = spec
                            .field
                            .map(|field| {
                                self.typed_expression(field, catalog, &mut pending, cancel)
                            })
                            .transpose()?
                            .flatten();
                        let output = spec.kind.output_type(input)?;
                        result.fields.push(OutputField {
                            name: self
                                .script
                                .arena()
                                .budget
                                .copy(&spec.alias, statement.span())?,
                            value: InferredType {
                                kind: output,
                                nullable: spec.kind != crate::AggregateKind::Count,
                                may_be_missing: false,
                            },
                        });
                    }
                }
                if !read.group_by.is_empty() {
                    if !matches!(statement.parsed(), P::DocumentExplain(_)) {
                        result.result = ResultType::GroupedAggregate;
                    }
                    result.fields = vec![
                        OutputField {
                            name: "key".into(),
                            value: InferredType {
                                kind: Some(ValueType::Object),
                                nullable: false,
                                may_be_missing: false,
                            },
                        },
                        OutputField {
                            name: "values".into(),
                            value: InferredType {
                                kind: Some(ValueType::Object),
                                nullable: false,
                                may_be_missing: false,
                            },
                        },
                    ];
                }
            }
            P::DocumentCreate(request) => {
                result.result = ResultType::Mutation;
                self.creation_types(request.document, catalog)?;
            }
            P::DocumentCreateMany(request) => {
                result.result = ResultType::Mutation;
                match self.script.arena().syntax(request.documents)?.kind() {
                    ExprKind::Array(values) => {
                        for id in values {
                            self.creation_types(*id, catalog)?;
                        }
                    }
                    _ => {
                        let V::Array(values) = self.value(request.documents)? else {
                            return Err(self.bad(request.documents).into());
                        };
                        if let Some(schema) = catalog.schema() {
                            for value in values {
                                schema.definition().prepare(
                                    value.clone(),
                                    orven_document::ValueLimits::default(),
                                )?;
                            }
                        }
                    }
                }
            }
            P::DocumentUpdate(request) => {
                result.result = ResultType::Mutation;
                if let Some(filter) = request.selection.predicate {
                    let kind =
                        self.typed_expression(filter.root(), catalog, &mut pending, cancel)?;
                    self.boolean_kind(kind, filter.root())?;
                }
                for assignment in &request.set {
                    let path = self.script.arena().field_path(assignment.path)?;
                    let expected = catalog.path_type(path, path.segments().len())?;
                    let kind =
                        self.typed_expression(assignment.value, catalog, &mut pending, cancel)?;
                    if matches!((expected.kind,kind),(Some(a),Some(b))if a!=b) {
                        return Err(self.bad(assignment.value).into());
                    }
                    if !expected.nullable
                        && matches!(
                            self.script.arena().syntax(assignment.value)?.kind(),
                            ExprKind::Literal(_) | ExprKind::Binding(_)
                        )
                        && matches!(self.value(assignment.value)?, V::Null)
                    {
                        return Err(self.bad(assignment.value).into());
                    }
                }
                for id in &request.unset {
                    let path = self.script.arena().field_path(*id)?;
                    catalog.path_type(path, path.segments().len())?;
                    if let [PathSegment::Field(name)] = path.segments()
                        && let Some(rule) = catalog
                            .schema()
                            .and_then(|s| s.definition().fields().get(name.as_str()))
                        && rule.required
                        && rule.default.is_none()
                        && rule.computed.is_none()
                    {
                        return Err(self.bad(*id).into());
                    }
                }
            }
            P::StateTransition(_) => {
                result.result = ResultType::Mutation;
            }
            P::DocumentDelete(request) => {
                result.result = ResultType::Mutation;
                if let Some(filter) = request.selection.predicate {
                    let kind =
                        self.typed_expression(filter.root(), catalog, &mut pending, cancel)?;
                    self.boolean_kind(kind, filter.root())?;
                }
            }
            P::BranchCreate(_) => result.result = ResultType::Branch,
            P::TransactionBegin(_) | P::TransactionCommit(_) | P::TransactionRollback(_) => {
                result.result = ResultType::Transaction
            }
            _ => {}
        }
        crate::lexer::check_cancel(cancel, statement.span().start())?;
        result.requires_runtime_checks = pending;
        Ok(result)
    }
}
