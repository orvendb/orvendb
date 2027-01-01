use crate::{
    ErrorCode, ExprId, ExprKind, FieldPath, LanguageError, ParameterProvider, ParsedOperation as P,
    QueryCount, QueryCursor, Script, Span,
};
use orven_core::{cancellation::CancellationToken, value::DocumentValue as V};
use orven_document::{ValueLimits, ValueType};

#[derive(Clone, Copy)]
pub enum BindingValue<'a> {
    Value(&'a V),
    DurationMillis(u64),
    Cursor(Option<&'a QueryCursor>),
}
pub struct NamedBinding<'a> {
    pub name: &'a str,
    pub value: BindingValue<'a>,
}
#[derive(Clone, Copy)]
pub struct BindingLimits {
    pub maximum_parameters: usize,
    pub maximum_working_bytes: usize,
}
impl Default for BindingLimits {
    fn default() -> Self {
        Self {
            maximum_parameters: 1024,
            maximum_working_bytes: 16_777_216,
        }
    }
}
pub trait BindingTypeResolver {
    fn field_type(&self, statement: usize, path: &FieldPath) -> Option<ValueType>;
}
impl<F: Fn(usize, &FieldPath) -> Option<ValueType>> BindingTypeResolver for F {
    fn field_type(&self, statement: usize, path: &FieldPath) -> Option<ValueType> {
        self(statement, path)
    }
}
struct Entry<'a> {
    name: &'a str,
    value: BindingValue<'a>,
    used: bool,
}
pub struct BoundParameters<'a> {
    entries: Vec<Entry<'a>>,
}
impl<'a> BoundParameters<'a> {
    pub fn canonical_data(&self, cancel: &CancellationToken) -> Result<Vec<u8>, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let mut total = 5usize;
        let mut count = 0u32;
        for entry in &self.entries {
            crate::lexer::check_cancel(cancel, 0)?;
            let payload = match entry.value {
                BindingValue::Cursor(_) => continue,
                BindingValue::DurationMillis(_) => 8,
                BindingValue::Value(value) => {
                    orven_document::measure_value(value, ValueLimits::default())
                        .map_err(|_| error(ErrorCode::Limit))?
                        .encoded_bytes
                }
            };
            total = total
                .saturating_add(9)
                .saturating_add(entry.name.len())
                .saturating_add(payload);
            count += 1;
            if total > 1_048_576 {
                return Err(error(ErrorCode::Limit));
            }
        }
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(total)?;
        bytes.push(1);
        bytes.extend_from_slice(&count.to_be_bytes());
        for entry in &self.entries {
            crate::lexer::check_cancel(cancel, 0)?;
            if matches!(entry.value, BindingValue::Cursor(_)) {
                continue;
            }
            bytes.extend_from_slice(&(entry.name.len() as u32).to_be_bytes());
            bytes.extend_from_slice(entry.name.as_bytes());
            match entry.value {
                BindingValue::Value(value) => {
                    let encoded = orven_document::encode_value(value, ValueLimits::default())
                        .map_err(|_| error(ErrorCode::Limit))?;
                    bytes.push(0);
                    bytes.extend_from_slice(&(encoded.len() as u32).to_be_bytes());
                    bytes.extend_from_slice(&encoded);
                }
                BindingValue::DurationMillis(value) => {
                    bytes.push(1);
                    bytes.extend_from_slice(&8u32.to_be_bytes());
                    bytes.extend_from_slice(&value.to_be_bytes());
                }
                BindingValue::Cursor(_) => {}
            }
        }
        Ok(bytes)
    }
    pub fn get(&self, name: &str) -> Option<BindingValue<'a>> {
        self.entries
            .binary_search_by_key(&name, |entry| entry.name)
            .ok()
            .and_then(|i| self.entries.get(i))
            .map(|entry| entry.value)
    }
}
impl ParameterProvider for BoundParameters<'_> {
    fn parameter(&self, name: &str) -> Option<&V> {
        match self.get(name) {
            Some(BindingValue::Value(value)) => Some(value),
            _ => None,
        }
    }
}
pub struct BoundScript<'a, 'source> {
    pub(crate) script: &'a Script<'source>,
    pub(crate) parameters: BoundParameters<'a>,
    pub(crate) needs_types: bool,
}
pub struct BoundPagination {
    pub limit: u64,
    pub offset: u64,
}
impl<'source> Script<'source> {
    pub fn bind<'a>(
        &'a self,
        values: &[NamedBinding<'a>],
        cancel: &CancellationToken,
    ) -> Result<BoundScript<'a, 'source>, LanguageError> {
        self.bind_with_types(
            values,
            &|_: usize, _: &FieldPath| None,
            BindingLimits::default(),
            cancel,
        )
    }
    pub fn bind_with_types<'a>(
        &'a self,
        values: &[NamedBinding<'a>],
        types: &dyn BindingTypeResolver,
        limits: BindingLimits,
        cancel: &CancellationToken,
    ) -> Result<BoundScript<'a, 'source>, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        if limits.maximum_parameters == 0
            || limits.maximum_parameters > 1024
            || limits.maximum_working_bytes == 0
            || limits.maximum_working_bytes > 67_108_864
        {
            return Err(error(ErrorCode::InvalidLimits));
        }
        if values.len() > limits.maximum_parameters {
            return Err(error(ErrorCode::Limit));
        }
        let mut used = self
            .usage()
            .accounted_bytes
            .saturating_add(values.len().saturating_mul(size_of::<Entry<'_>>()));
        if used > limits.maximum_working_bytes {
            return Err(error(ErrorCode::Limit));
        }
        for value in values {
            crate::lexer::check_cancel(cancel, 0)?;
            let mut bytes = value.name.bytes();
            if value.name.len() > 128
                || !bytes
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(error(ErrorCode::InvalidParameter));
            }
            used = used.saturating_add(value.name.len());
            let amount = match value.value {
                BindingValue::Value(value) => {
                    orven_document::measure_value(value, ValueLimits::default())
                        .map_err(|_| error(ErrorCode::Limit))?
                        .estimated_memory_bytes
                }
                BindingValue::DurationMillis(value)
                    if value > 0
                        && value <= self.arena().budget.limits().maximum_duration_millis =>
                {
                    size_of::<u64>()
                }
                BindingValue::DurationMillis(_) => return Err(error(ErrorCode::BindingType)),
                BindingValue::Cursor(Some(cursor)) => cursor.memory_bytes(),
                BindingValue::Cursor(None) => 0,
            };
            used = used.saturating_add(amount);
            if used > limits.maximum_working_bytes {
                return Err(error(ErrorCode::Limit));
            }
        }
        let mut entries = Vec::new();
        entries.try_reserve_exact(values.len())?;
        if used.saturating_add(
            (entries.capacity() - values.len()).saturating_mul(size_of::<Entry<'_>>()),
        ) > limits.maximum_working_bytes
        {
            return Err(error(ErrorCode::Limit));
        }
        for value in values {
            entries.push(Entry {
                name: value.name,
                value: value.value,
                used: false,
            });
        }
        entries.sort_unstable_by_key(|entry| entry.name);
        if entries
            .windows(2)
            .any(|pair| matches!(pair,[a,b]if a.name==b.name))
        {
            return Err(error(ErrorCode::InvalidParameter));
        }
        for node in self.arena().nodes() {
            crate::lexer::check_cancel(cancel, node.span().start())?;
            if let ExprKind::Binding(name) = node.kind() {
                let index = entries
                    .binary_search_by_key(&name.as_str(), |entry| entry.name)
                    .map_err(|_| LanguageError::new(ErrorCode::BindingMissing, node.span()))?;
                if let Some(entry) = entries.get_mut(index) {
                    entry.used = true;
                }
            }
        }
        if entries.iter().any(|entry| !entry.used) {
            return Err(error(ErrorCode::BindingExtra));
        }
        let mut bound = BoundScript {
            script: self,
            parameters: BoundParameters { entries },
            needs_types: false,
        };
        bound.validate(types, cancel)?;
        Ok(bound)
    }
}
impl<'a, 'source> BoundScript<'a, 'source> {
    pub fn parameters(&self) -> &BoundParameters<'a> {
        &self.parameters
    }
    pub fn requires_catalog_types(&self) -> bool {
        self.needs_types
    }
    pub fn require_resolved_types(&self) -> Result<(), LanguageError> {
        if self.needs_types {
            Err(error(ErrorCode::ExecutionUnsupported))
        } else {
            Ok(())
        }
    }
    pub(crate) fn value(&self, id: ExprId) -> Result<&'a V, LanguageError> {
        let node = self.script.arena().syntax(id)?;
        match node.kind() {
            ExprKind::Literal(value) => Ok(value),
            ExprKind::Binding(name) => match self.parameters.get(name) {
                Some(BindingValue::Value(value)) => Ok(value),
                _ => Err(self.bad(id)),
            },
            _ => Err(self.bad(id)),
        }
    }
    pub(crate) fn bad(&self, id: ExprId) -> LanguageError {
        LanguageError::new(
            ErrorCode::BindingType,
            self.script
                .arena()
                .node(id)
                .map_or(Span::at(0, 0), |node| node.span()),
        )
    }
    pub(crate) fn string(&self, id: ExprId) -> Result<&str, LanguageError> {
        match self.value(id)? {
            V::String(value) => Ok(value),
            _ => Err(self.bad(id)),
        }
    }
    pub(crate) fn natural(&self, id: ExprId, positive: bool) -> Result<u64, LanguageError> {
        let value = match self.value(id)? {
            V::Integer(n) => u64::try_from(*n).ok(),
            V::Unsigned(n) => Some(*n),
            _ => None,
        }
        .filter(|n| !positive || *n > 0)
        .ok_or_else(|| self.bad(id))?;
        Ok(value)
    }
    fn revision(&self, id: ExprId) -> Result<(), LanguageError> {
        self.string(id)?
            .parse::<orven_core::Revision>()
            .map_err(|_| self.bad(id))?;
        Ok(())
    }
    fn count(&self, value: QueryCount, positive: bool, maximum: u64) -> Result<u64, LanguageError> {
        let number = match value {
            QueryCount::Literal(value) => value,
            QueryCount::Binding(id) => self.natural(id, positive)?,
        };
        if number > maximum || positive && number == 0 {
            return Err(error(ErrorCode::BindingType));
        }
        Ok(number)
    }
    pub fn pagination(&self, statement: usize) -> Result<BoundPagination, LanguageError> {
        let read = match self
            .script
            .statements()
            .get(statement.saturating_sub(1))
            .map(|s| s.parsed())
        {
            Some(P::DocumentRead(read) | P::DocumentExplain(read)) if statement > 0 => read,
            _ => return Err(error(ErrorCode::BindingType)),
        };
        Ok(BoundPagination {
            limit: self.count(read.pagination.limit, true, crate::MAXIMUM_QUERY_LIMIT)?,
            offset: self.count(read.pagination.offset, false, crate::MAXIMUM_QUERY_OFFSET)?,
        })
    }
    pub fn cursor<'b>(
        &'b self,
        statement: usize,
        current: &crate::CursorContext,
        cancel: &CancellationToken,
    ) -> Result<Option<&'b [u8]>, LanguageError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let read = match self
            .script
            .statements()
            .get(statement.saturating_sub(1))
            .map(|s| s.parsed())
        {
            Some(P::DocumentRead(read) | P::DocumentExplain(read)) if statement > 0 => read,
            _ => return Err(error(ErrorCode::BindingType)),
        };
        let Some(id) = read.cursor else {
            return Ok(None);
        };
        match self.script.arena().syntax(id)?.kind() {
            ExprKind::Binding(name) => match self.parameters.get(name) {
                Some(BindingValue::Cursor(Some(cursor))) => {
                    Ok(Some(cursor.continuation(current, cancel)?))
                }
                Some(BindingValue::Cursor(None)) => Ok(None),
                _ => Err(self.bad(id)),
            },
            _ => Err(self.bad(id)),
        }
    }
    fn data(&self, id: ExprId, cancel: &CancellationToken) -> Result<(), LanguageError> {
        crate::lexer::check_cancel(cancel, self.script.arena().syntax(id)?.span().start())?;
        match self.script.arena().syntax(id)?.kind() {
            ExprKind::Binding(_) => {
                self.value(id)?;
            }
            ExprKind::Object(fields) => {
                for field in fields {
                    self.data(field.value(), cancel)?;
                }
            }
            ExprKind::Array(values) => {
                for value in values {
                    self.data(*value, cancel)?;
                }
            }
            ExprKind::Literal(_) => {}
            _ => return Err(self.bad(id)),
        }
        Ok(())
    }
    fn document(&self, id: ExprId, cancel: &CancellationToken) -> Result<(), LanguageError> {
        if let ExprKind::Binding(_) = self.script.arena().syntax(id)?.kind()
            && !matches!(self.value(id)?, V::Object(_))
        {
            return Err(self.bad(id));
        }
        self.data(id, cancel)
    }
    fn expectations(&self, selection: &crate::MutationSelection) -> Result<(), LanguageError> {
        if let Some(id) = selection.expect.matched {
            let value = self.natural(id, false)?;
            if selection.mode == crate::MutationMode::One && value != 1 {
                return Err(self.bad(id));
            }
        }
        if let Some(id) = selection.expect.revision {
            self.revision(id)?;
        }
        Ok(())
    }
    fn index_name(&self, id: ExprId) -> Result<(), LanguageError> {
        let value = self.string(id)?;
        if value.is_empty()
            || value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(self.bad(id));
        }
        Ok(())
    }
    fn validate(
        &mut self,
        types: &dyn BindingTypeResolver,
        cancel: &CancellationToken,
    ) -> Result<(), LanguageError> {
        let script = self.script;
        for (index, statement) in script.statements().iter().enumerate() {
            crate::lexer::check_cancel(cancel, statement.span().start())?;
            let result = (|| {
                if let Some(declaration) = statement.body().schema() {
                    let version = declaration
                        .version
                        .map(|id| self.natural(id, true))
                        .transpose()?
                        .unwrap_or(1);
                    if statement.operation() == crate::Operation::SchemaDefine && version != 1 {
                        return Err(error(ErrorCode::BindingType));
                    }
                    if let Some(id) = declaration.if_version
                        && self.natural(id, true)?.checked_add(1) != Some(version)
                    {
                        return Err(self.bad(id));
                    }
                    if let Some(id) = declaration.if_revision {
                        self.revision(id)?;
                    }
                }
                match statement.parsed() {
                    P::StateTransition(request) => {
                        self.string(request.id)?
                            .parse::<orven_core::RecordId>()
                            .map_err(|_| self.bad(request.id))?;
                        self.index_name(request.action)?;
                        self.revision(request.if_revision)?;
                        self.revision(request.if_state_revision)?;
                        if let Some(id) = request.request_id {
                            self.index_name(id)?;
                        }
                    }
                    P::BranchCreate(request) => {
                        orven_branch::validate_branch_name(self.string(request.name)?)
                            .map_err(|_| self.bad(request.name))?;
                        match request.source {
                            crate::BranchSource::Branch(id) => {
                                orven_branch::validate_branch_name(self.string(id)?)
                                    .map_err(|_| self.bad(id))?
                            }
                            crate::BranchSource::Snapshot(id) => {
                                self.string(id)?
                                    .parse::<orven_core::identifier::SnapshotId>()
                                    .map_err(|_| self.bad(id))?;
                            }
                        }
                    }
                    P::CollectionCreate(request) => {
                        self.string(request.name)?
                            .parse::<orven_core::CollectionId>()
                            .map_err(|_| self.bad(request.name))?;
                    }
                    P::CollectionDrop(request) => self.revision(request.if_revision)?,
                    P::IndexCreate(request) => self.index_name(request.name)?,
                    P::IndexDrop(request) | P::IndexRebuild(request) => {
                        self.index_name(request.name)?;
                        self.revision(request.if_generation)?;
                    }
                    P::DocumentCreate(request) => self.document(request.document, cancel)?,
                    P::DocumentCreateMany(request) => {
                        match script.arena().syntax(request.documents)?.kind() {
                            ExprKind::Array(values) => {
                                for value in values {
                                    self.document(*value, cancel)?;
                                }
                            }
                            ExprKind::Binding(_) => {
                                let V::Array(values) = self.value(request.documents)? else {
                                    return Err(self.bad(request.documents));
                                };
                                if values.is_empty()
                                    || values.len() > 256
                                    || values.iter().any(|v| !matches!(v, V::Object(_)))
                                {
                                    return Err(self.bad(request.documents));
                                }
                            }
                            _ => return Err(self.bad(request.documents)),
                        }
                    }
                    P::DocumentRead(request) | P::DocumentExplain(request) => {
                        self.pagination(index + 1)?;
                        if let Some(id) = request.snapshot {
                            self.string(id)?
                                .parse::<orven_core::identifier::SnapshotId>()
                                .map_err(|_| self.bad(id))?;
                        }
                        if let Some(id) = request.cursor {
                            let ExprKind::Binding(name) = script.arena().syntax(id)?.kind() else {
                                return Err(self.bad(id));
                            };
                            if !matches!(self.parameters.get(name), Some(BindingValue::Cursor(_))) {
                                return Err(self.bad(id));
                            }
                        }
                        if let Some(filter) = request.filter {
                            let kind = self.infer(filter.root(), index + 1, types, cancel)?;
                            self.boolean_kind(kind, filter.root())?;
                        }
                    }
                    P::DocumentUpdate(request) => {
                        self.expectations(&request.selection)?;
                        self.check_selection(&request.selection, cancel)?;
                        if let Some(filter) = request.selection.predicate {
                            let kind = self.infer(filter.root(), index + 1, types, cancel)?;
                            self.boolean_kind(kind, filter.root())?;
                        }
                        for assignment in &request.set {
                            let kind = self.infer(assignment.value, index + 1, types, cancel)?;
                            let path = script.arena().field_path(assignment.path)?;
                            match types.field_type(index + 1, path) {
                                Some(ValueType::Any) => {}
                                Some(expected) if kind.is_some_and(|kind| kind != expected) => {
                                    return Err(self.bad(assignment.value));
                                }
                                Some(_) => {}
                                None => self.needs_types = true,
                            }
                        }
                    }
                    P::DocumentDelete(request) => {
                        self.expectations(&request.selection)?;
                        self.check_selection(&request.selection, cancel)?;
                        if let Some(filter) = request.selection.predicate {
                            let kind = self.infer(filter.root(), index + 1, types, cancel)?;
                            self.boolean_kind(kind, filter.root())?;
                        }
                    }
                    P::TransactionBegin(request) => {
                        if let crate::TransactionIsolation::Binding(id) = request.isolation
                            && !matches!(self.string(id)?, "snapshot" | "validated")
                        {
                            return Err(self.bad(id));
                        }
                        if let Some(id) = request.timeout {
                            match script.arena().syntax(id)?.kind() {
                                ExprKind::DurationMillis(_) => {}
                                ExprKind::Binding(name) => {
                                    if !matches!(
                                        self.parameters.get(name),
                                        Some(BindingValue::DurationMillis(_))
                                    ) {
                                        return Err(self.bad(id));
                                    }
                                }
                                _ => return Err(self.bad(id)),
                            }
                        }
                    }
                    P::Pending if statement.body().expression().is_some() => {
                        return Err(error(ErrorCode::ExecutionUnsupported));
                    }
                    _ => {}
                }
                Ok(())
            })();
            result.map_err(|e| e.in_statement(index + 1))?;
        }
        Ok(())
    }
}
fn error(code: ErrorCode) -> LanguageError {
    LanguageError::new(code, Span::at(0, 0))
}
