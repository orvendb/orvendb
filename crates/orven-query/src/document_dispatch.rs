use crate::{
    BinaryOperator as B, BoundScript, ErrorCode, EvaluationContext, ExecutionError, ExprId,
    ExprKind, ParsedOperation as P, PathRoot, PathSegment, PinnedCatalog, Projection,
    RecordContext, RecordMetadata, execution_error::failure,
};
use orven_catalog::CatalogError;
use orven_core::{
    RecordId, Revision,
    cancellation::CancellationToken,
    page::PageReader,
    value::{DocumentValue as V, FieldValue},
};
use orven_document::{PatchOperation, RecordIdentity, SchemaIdentity, ValueLimits};
use orven_tx::{
    DocumentBatchLimits, DocumentExpectation, DocumentInput, DocumentRevisionToken,
    PendingDocumentBatch, PendingDocumentWrite, Transaction,
};
use std::collections::BTreeMap;

pub enum StagedDocumentChange {
    StateTransition {
        state: Box<orven_tx::state::RecordState>,
        write: Option<PendingDocumentWrite>,
        replayed: bool,
    },
    Created(PendingDocumentWrite),
    Updated(PendingDocumentWrite),
    Deleted(PendingDocumentWrite),
    CreatedMany(PendingDocumentBatch),
}
impl StagedDocumentChange {
    pub fn writes(&self) -> &[PendingDocumentWrite] {
        match self {
            Self::StateTransition { write, .. } => write.as_ref().map_or(&[], std::slice::from_ref),
            Self::Created(p) | Self::Updated(p) | Self::Deleted(p) => std::slice::from_ref(p),
            Self::CreatedMany(p) => p.writes(),
        }
    }
}
pub struct QueryRow {
    pub lifecycle: Option<V>,
    pub identity: RecordIdentity,
    pub revision: Revision,
    pub schema: Option<SchemaIdentity>,
    pub body: V,
}
impl BoundScript<'_, '_> {
    fn ungroup(&self, mut id: ExprId) -> Result<ExprId, ExecutionError> {
        while let ExprKind::Group(inner) = self.script.arena().syntax(id)?.kind() {
            id = *inner;
        }
        Ok(id)
    }
    fn metadata_id(&self, id: ExprId) -> Result<bool, ExecutionError> {
        let id = self.ungroup(id)?;
        Ok(
            matches!(self.script.arena().syntax(id)?.kind(),ExprKind::Path(path)if path.root()==PathRoot::Metadata&&matches!(path.segments(),[PathSegment::Field(name)]if name.as_str()=="id")),
        )
    }
    fn point_anchor(&self, id: ExprId) -> Result<Option<RecordId>, ExecutionError> {
        let id = self.ungroup(id)?;
        match self.script.arena().syntax(id)?.kind() {
            ExprKind::Binary {
                operator: B::And,
                left,
                right,
            } => {
                if let Some(id) = self.point_anchor(*left)? {
                    Ok(Some(id))
                } else {
                    self.point_anchor(*right)
                }
            }
            ExprKind::Binary {
                operator: B::Equal,
                left,
                right,
            } => {
                let value = if self.metadata_id(*left)? {
                    Some(*right)
                } else if self.metadata_id(*right)? {
                    Some(*left)
                } else {
                    None
                };
                let Some(id) = value else { return Ok(None) };
                let id = self.ungroup(id)?;
                if matches!(self.value(id)?, V::Null) {
                    return Ok(None);
                }
                Ok(Some(self.string(id)?.parse().map_err(|_| self.bad(id))?))
            }
            _ => Ok(None),
        }
    }
    pub(crate) fn point_id(
        &self,
        filter: Option<crate::TypedFilter>,
    ) -> Result<RecordId, ExecutionError> {
        self.point_anchor(
            filter
                .ok_or_else(|| failure(ErrorCode::ExecutionUnsupported))?
                .root(),
        )?
        .ok_or_else(|| failure(ErrorCode::ExecutionUnsupported))
    }
    fn ensure_document_statement<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        catalog.check(self, catalog.statement())?;
        self.operation_types(catalog, cancel)?;
        Ok(())
    }
    pub fn read_exact<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Option<QueryRow>, ExecutionError> {
        if self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .is_some_and(|s| s.using().is_some())
        {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        self.read_exact_owned(catalog, None, cancel)
    }
    pub(crate) fn read_exact_owned<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        mut transaction: Option<&mut Transaction<'_, '_, R>>,
        cancel: &CancellationToken,
    ) -> Result<Option<QueryRow>, ExecutionError> {
        self.ensure_document_statement(catalog, cancel)?;
        let read = match self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .map(|s| s.parsed())
        {
            Some(P::DocumentRead(read)) => read,
            _ => return Err(failure(ErrorCode::ExecutionUnsupported)),
        };
        if self.pagination(catalog.statement())?.offset != 0 || read.cursor.is_some() {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        let id = self.point_id(read.filter)?;
        let collection = catalog.collection().ok_or(CatalogError::Missing)?;
        if let Some(tx) = transaction.as_deref() {
            catalog.check_transaction(tx)?;
        }
        let lifecycle = match transaction.as_deref_mut() {
            Some(tx) => tx.lifecycle_inspection(collection.id(), &id, cancel)?,
            None => orven_tx::DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?
                .lifecycle_inspection(collection.id(), &id, catalog.lifecycle_time(), cancel)?,
        };
        let record = match transaction {
            Some(tx) => {
                catalog.check_transaction(tx)?;
                if read.include_invalid {
                    tx.document(collection.id(), &id, ValueLimits::default(), cancel)?
                } else {
                    tx.effective_document(collection.id(), &id, cancel)?
                }
            }
            None => {
                let snapshot =
                    orven_tx::DocumentSnapshot::new(catalog.reader(), catalog.selection().pin())?;
                if read.include_invalid {
                    snapshot.document(collection.id(), &id, ValueLimits::default(), cancel)?
                } else {
                    snapshot.effective_document(
                        collection.id(),
                        &id,
                        catalog.lifecycle_time(),
                        cancel,
                    )?
                }
            }
        };
        let Some(record) = record else {
            return Ok(None);
        };
        let identity = record.identity().clone();
        let revision = record.revision();
        let schema = record.schema();
        let projected = {
            let body = record
                .body()
                .ok_or(orven_document::DocumentError::Missing)?;
            let metadata = RecordMetadata::new(identity.record().clone(), revision)
                .with_lifecycle(lifecycle.as_ref());
            let context = RecordContext::new(body.value(), &metadata, self.parameters(), cancel)?;
            if let Some(filter) = read.filter
                && !filter.matches(self.script.arena(), &context, cancel)?
            {
                return Ok(None);
            }
            for key in &read.ordering {
                if matches!(
                    context.sort_value(self.script.arena(), key)?,
                    FieldValue::Present(V::Array(_) | V::Object(_))
                ) {
                    return Err(failure(ErrorCode::TypeMismatch));
                }
            }
            match &read.projection {
                Projection::All => None,
                Projection::Fields(fields) => {
                    let mut result = BTreeMap::new();
                    let mut bytes = 16usize;
                    let mut budget = self
                        .script
                        .arena()
                        .budget
                        .temporary(0, crate::Span::at(0, 0))?;
                    for field in fields {
                        crate::lexer::check_cancel(cancel, 0)?;
                        let path = self.script.arena().field_path(field.path)?;
                        if let FieldValue::Present(value) = context.field(path)? {
                            let footprint =
                                orven_document::measure_value(value, ValueLimits::default())?;
                            bytes = bytes
                                .saturating_add(footprint.encoded_bytes)
                                .saturating_add(field.output.len())
                                .saturating_add(16);
                            if bytes > 1_048_576 {
                                return Err(failure(ErrorCode::Limit));
                            }
                            budget.add(
                                footprint
                                    .estimated_memory_bytes
                                    .saturating_add(footprint.encoded_bytes)
                                    .saturating_add(2048),
                                crate::Span::at(0, 0),
                            )?;
                            let value = orven_document::decode_value(
                                &orven_document::encode_value(value, ValueLimits::default())?,
                                ValueLimits::default(),
                            )?;
                            result.insert(field.output.clone(), value);
                        }
                    }
                    let value = V::Object(result);
                    orven_document::measure_value(&value, ValueLimits::default())?;
                    Some(value)
                }
            }
        };
        let body = match projected {
            Some(value) => value,
            None => record
                .into_body()
                .ok_or(orven_document::DocumentError::Missing)?
                .into_value(),
        };
        Ok(Some(QueryRow {
            lifecycle,
            identity,
            revision,
            schema,
            body,
        }))
    }
    fn native_path(&self, id: ExprId) -> Result<orven_document::FieldPath, ExecutionError> {
        let path = self.script.arena().field_path(id)?;
        if path.root() != PathRoot::Document {
            return Err(self.bad(id).into());
        }
        let mut segments = Vec::new();
        segments.try_reserve_exact(path.segments().len())?;
        for segment in path.segments() {
            segments.push(match segment {
                PathSegment::Field(name) => {
                    orven_document::PathSegment::Field(name.as_str().to_owned())
                }
                PathSegment::Index(index) => orven_document::PathSegment::Index(*index as usize),
            });
        }
        Ok(orven_document::FieldPath::new(segments)?)
    }
    fn exact_selection<R: PageReader + ?Sized>(
        &self,
        tx: &mut Transaction<'_, '_, R>,
        collection: &orven_core::CollectionId,
        selection: &crate::MutationSelection,
        cancel: &CancellationToken,
    ) -> Result<(RecordId, Option<DocumentRevisionToken>), ExecutionError> {
        let cardinality = self.mutation_cardinality(selection)?;
        if cardinality.maximum_matches != 1 || cardinality.selects_all {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        let id = self.point_id(selection.predicate)?;
        let record = tx
            .effective_document(collection, &id, cancel)?
            .ok_or_else(|| failure(ErrorCode::PreconditionFailed))?;
        let details = tx.lifecycle_inspection(collection, &id, cancel)?;
        let metadata =
            RecordMetadata::new(id.clone(), record.revision()).with_lifecycle(details.as_ref());
        let body = record
            .body()
            .ok_or(orven_document::DocumentError::Missing)?;
        let context = RecordContext::new(body.value(), &metadata, self.parameters(), cancel)?;
        if let Some(filter) = selection.predicate
            && !filter.matches(self.script.arena(), &context, cancel)?
        {
            return Err(failure(ErrorCode::PreconditionFailed));
        }
        cardinality.check_actual(1)?;
        let token = selection
            .expect
            .revision
            .map(|expected| {
                let revision = self
                    .string(expected)?
                    .parse()
                    .map_err(|_| self.bad(expected))?;
                if revision != record.revision() {
                    return Err(failure(ErrorCode::PreconditionFailed));
                }
                Ok::<_, ExecutionError>(DocumentRevisionToken::new(
                    record.identity().clone(),
                    tx.identity().branch().clone(),
                    revision,
                )?)
            })
            .transpose()?;
        Ok((id, token))
    }
    pub fn stage_document<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        tx: Transaction<'reader, 'source, R>,
        cancel: &CancellationToken,
    ) -> Result<(Transaction<'reader, 'source, R>, StagedDocumentChange), ExecutionError> {
        if self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .is_some_and(|s| s.using().is_some())
        {
            return Err(failure(ErrorCode::InvalidTransactionHandle));
        }
        self.stage_document_owned(catalog, tx, cancel)
    }
    pub(crate) fn stage_document_owned<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        mut tx: Transaction<'reader, 'source, R>,
        cancel: &CancellationToken,
    ) -> Result<(Transaction<'reader, 'source, R>, StagedDocumentChange), ExecutionError> {
        self.ensure_document_statement(catalog, cancel)?;
        catalog.check_transaction(&tx)?;
        let collection = catalog.collection().ok_or(CatalogError::Missing)?;
        let statement = self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        match statement.parsed() {
            P::DocumentCreate(request) => {
                let value = self.materialize(request.document, cancel)?;
                let (tx, pending) = tx.insert_document(
                    collection.id(),
                    None,
                    value,
                    ValueLimits::default(),
                    cancel,
                )?;
                Ok((tx, StagedDocumentChange::Created(pending)))
            }
            P::DocumentCreateMany(request) => {
                let V::Array(values) = self.materialize(request.documents, cancel)? else {
                    return Err(self.bad(request.documents).into());
                };
                let batch = DocumentBatchLimits::default();
                if values.is_empty() || values.len() > batch.maximum_records {
                    return Err(failure(ErrorCode::Limit));
                }
                let schema = tx.active_schema(collection.id(), cancel)?;
                let mut inputs = Vec::new();
                inputs.try_reserve_exact(values.len())?;
                let mut bytes = 0usize;
                for value in values {
                    crate::lexer::check_cancel(cancel, 0)?;
                    let value = match &schema {
                        Some(schema) => {
                            schema.definition().prepare(value, ValueLimits::default())?
                        }
                        None => value,
                    };
                    let footprint = orven_document::measure_value(&value, ValueLimits::default())?;
                    bytes = bytes
                        .saturating_add(footprint.estimated_memory_bytes)
                        .saturating_add(footprint.encoded_bytes)
                        .saturating_add(1024);
                    if bytes > batch.maximum_input_bytes
                        || bytes
                            > tx.limits()
                                .maximum_bytes()
                                .saturating_sub(tx.tracked_bytes())
                    {
                        return Err(failure(ErrorCode::Limit));
                    }
                    inputs.push(DocumentInput { id: None, value });
                }
                let (tx, pending) = tx.insert_documents(
                    collection.id(),
                    inputs,
                    ValueLimits::default(),
                    DocumentBatchLimits::default(),
                    cancel,
                )?;
                Ok((tx, StagedDocumentChange::CreatedMany(pending)))
            }
            P::DocumentUpdate(request) => {
                let (id, token) =
                    self.exact_selection(&mut tx, collection.id(), &request.selection, cancel)?;
                let record = tx
                    .document(collection.id(), &id, ValueLimits::default(), cancel)?
                    .ok_or_else(|| failure(ErrorCode::PreconditionFailed))?;
                let details = tx.lifecycle_inspection(collection.id(), &id, cancel)?;
                let metadata = RecordMetadata::new(id.clone(), record.revision())
                    .with_lifecycle(details.as_ref());
                let body = record
                    .body()
                    .ok_or(orven_document::DocumentError::Missing)?;
                let context =
                    RecordContext::new(body.value(), &metadata, self.parameters(), cancel)?;
                let mut operations = Vec::new();
                operations
                    .try_reserve_exact(request.set.len().saturating_add(request.unset.len()))?;
                for assignment in &request.set {
                    operations.push(PatchOperation::Set {
                        path: self.native_path(assignment.path)?,
                        value: self.materialize_with_context(
                            assignment.value,
                            Some(&context),
                            cancel,
                        )?,
                    });
                }
                for path in &request.unset {
                    let path = self.native_path(*path)?;
                    if path
                        .segments()
                        .iter()
                        .any(|s| matches!(s, orven_document::PathSegment::Index(_)))
                    {
                        return Err(failure(ErrorCode::ExecutionUnsupported));
                    }
                    operations.push(PatchOperation::Remove { path });
                }
                let (tx, pending) = tx.patch_document_if(
                    collection.id(),
                    &id,
                    &operations,
                    token
                        .as_ref()
                        .map_or(DocumentExpectation::Any, DocumentExpectation::Exact),
                    ValueLimits::default(),
                    cancel,
                )?;
                Ok((tx, StagedDocumentChange::Updated(pending)))
            }
            P::DocumentDelete(request) => {
                let (id, token) =
                    self.exact_selection(&mut tx, collection.id(), &request.selection, cancel)?;
                let (tx, pending) = tx.delete_document_if(
                    collection.id(),
                    &id,
                    token
                        .as_ref()
                        .map_or(DocumentExpectation::Any, DocumentExpectation::Exact),
                    ValueLimits::default(),
                    cancel,
                )?;
                Ok((tx, StagedDocumentChange::Deleted(pending)))
            }
            _ => Err(failure(ErrorCode::ExecutionUnsupported)),
        }
    }
}
