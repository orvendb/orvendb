use crate::{
    BinaryOperator as B, BoundScript, ErrorCode, ExecutionError, ExprId, ExprKind, PathRoot,
    PathSegment, PinnedCatalog, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, value::DocumentValue as V};
use orven_index::{IndexBounds, IndexDefinition};
use std::ops::Bound;
pub struct IndexCandidate {
    pub definition: IndexDefinition,
    pub bounds: Option<IndexBounds>,
    pub reason: &'static str,
}
struct Atom<'a> {
    field: Option<&'a str>,
    operator: B,
    value: &'a V,
}
impl BoundScript<'_, '_> {
    pub(crate) fn shareable_filter<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<bool, ExecutionError> {
        match self.read_request(catalog.statement())?.filter {
            None => Ok(true),
            Some(filter) => self.scalar_atom(filter.root(), catalog, cancel, &mut Vec::new()),
        }
    }

    fn scalar_atom<'a, R: PageReader + ?Sized>(
        &'a self,
        id: ExprId,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
        atoms: &mut Vec<Atom<'a>>,
    ) -> Result<bool, ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let id = self.scalar_ungroup(id)?;
        let ExprKind::Binary {
            operator,
            left,
            right,
        } = self.script.arena().syntax(id)?.kind()
        else {
            return Ok(false);
        };
        if *operator == B::And {
            return Ok(self.scalar_atom(*left, catalog, cancel, atoms)?
                && self.scalar_atom(*right, catalog, cancel, atoms)?);
        }
        if !matches!(
            operator,
            B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
        ) {
            return Ok(false);
        }
        let mut operator = *operator;
        let (mut path, mut value) = (self.scalar_ungroup(*left)?, self.scalar_ungroup(*right)?);
        if !matches!(self.script.arena().syntax(path)?.kind(), ExprKind::Path(_)) {
            std::mem::swap(&mut path, &mut value);
            operator = match operator {
                B::Less => B::Greater,
                B::LessEqual => B::GreaterEqual,
                B::Greater => B::Less,
                B::GreaterEqual => B::LessEqual,
                o => o,
            };
        }
        let ExprKind::Path(path) = self.script.arena().syntax(path)?.kind() else {
            return Ok(false);
        };
        let [PathSegment::Field(field)] = path.segments() else {
            return Ok(false);
        };
        if !matches!(
            self.script.arena().syntax(value)?.kind(),
            ExprKind::Literal(_) | ExprKind::Binding(_)
        ) {
            return Ok(false);
        }
        let value = self.value(value)?;
        let kind = catalog.path_type(path, 1)?.kind;
        if kind.is_none_or(|k| {
            matches!(
                k,
                crate::ValueType::Any | crate::ValueType::Object | crate::ValueType::Array
            )
        }) || !matches!(value, V::Null) && kind.map(|k| k.label()) != Some(value.kind())
        {
            return Ok(false);
        }
        atoms.try_reserve(1)?;
        atoms.push(Atom {
            field: if path.root() == PathRoot::Document {
                Some(field.as_str())
            } else {
                None
            },
            operator,
            value,
        });
        Ok(true)
    }
    fn scalar_ungroup(&self, mut id: ExprId) -> Result<ExprId, ExecutionError> {
        while let ExprKind::Group(inner) = self.script.arena().syntax(id)?.kind() {
            id = *inner;
        }
        Ok(id)
    }
    pub fn index_candidates<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Vec<IndexCandidate>, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        self.operation_types(catalog, cancel)?;
        let read = self.read_request(catalog.statement())?;
        let mut atoms = Vec::new();
        let total = match read.filter {
            Some(filter) => self.scalar_atom(filter.root(), catalog, cancel, &mut atoms)?,
            None => false,
        };
        let mut candidates = Vec::new();
        candidates.try_reserve_exact(catalog.indexes().len())?;
        for definition in catalog.indexes() {
            crate::lexer::check_cancel(cancel, 0)?;
            let mut bounds = None;
            let mut reason = "predicate_not_total_flat_comparisons";
            if total {
                let mut prefix = Vec::new();
                let mut range = None;
                for field in definition.fields() {
                    let [name] = field.path.as_slice() else {
                        break;
                    };
                    if let Some(atom) = atoms.iter().find(|a| {
                        a.field == Some(name.as_str())
                            && a.operator == B::Equal
                            && !matches!(a.value, V::Null)
                    }) {
                        prefix.push(Some(atom.value));
                        continue;
                    }
                    range = atoms.iter().find(|a| {
                        a.field == Some(name.as_str())
                            && matches!(
                                a.operator,
                                B::Less | B::LessEqual | B::Greater | B::GreaterEqual
                            )
                            && !matches!(a.value, V::Null)
                    });
                    break;
                }
                let covered = prefix.len() + usize::from(range.is_some());
                reason = if covered == 0 {
                    "no_leading_predicate"
                } else if definition.sparse() && covered != definition.fields().len() {
                    "sparse_unconstrained_fields"
                } else {
                    "compatible_leading_predicate"
                };
                if covered > 0 && (!definition.sparse() || covered == definition.fields().len()) {
                    bounds = Some(
                        if let Some(atom) = range {
                            let (lower, upper) = match atom.operator {
                                B::Greater => (Bound::Excluded(Some(atom.value)), Bound::Unbounded),
                                B::GreaterEqual => {
                                    (Bound::Included(Some(atom.value)), Bound::Unbounded)
                                }
                                B::Less => (Bound::Unbounded, Bound::Excluded(Some(atom.value))),
                                B::LessEqual => {
                                    (Bound::Unbounded, Bound::Included(Some(atom.value)))
                                }
                                _ => return Err(failure(ErrorCode::InvalidArgument)),
                            };
                            IndexBounds::range(definition, &prefix, lower, upper)
                        } else {
                            IndexBounds::prefix(definition, &prefix)
                        }
                        .map_err(orven_tx::TransactionError::from)?,
                    );
                }
            }
            candidates.push(IndexCandidate {
                definition: definition.clone(),
                bounds,
                reason,
            });
        }
        Ok(candidates)
    }
}
