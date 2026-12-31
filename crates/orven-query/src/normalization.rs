use crate::{
    BoundScript, ErrorCode, ExecutionError, ExprId, ExprKind, PathSegment, execution_error::failure,
};
use orven_core::cancellation::CancellationToken;
use sha2::{Digest, Sha256};
pub const QUERY_SEMANTIC_VERSION: u32 = 1;
fn part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}
impl BoundScript<'_, '_> {
    pub fn normalized_query(
        &self,
        statement: usize,
        cancel: &CancellationToken,
    ) -> Result<[u8; 32], ExecutionError> {
        self.read_request(statement)?;
        let statement = self
            .script
            .statements()
            .get(statement.saturating_sub(1))
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let root = statement
            .body()
            .expression()
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let mut hash = Sha256::new();
        hash.update(QUERY_SEMANTIC_VERSION.to_be_bytes());
        hash.update(crate::GRAMMAR_VERSION.to_be_bytes());
        part(&mut hash, statement.operation().spelling().as_bytes());
        let ExprKind::Object(fields) = self.script.arena().syntax(root)?.kind() else {
            return Err(failure(ErrorCode::InvalidArgument));
        };
        let mut fields: Vec<_> = fields.iter().collect();
        fields.sort_by(|a, b| a.name().cmp(b.name()));
        for field in fields {
            part(&mut hash, field.name().as_bytes());
            self.normalize_expression(field.value(), &mut hash, cancel)?;
        }
        Ok(hash.finalize().into())
    }
    fn normalize_expression(
        &self,
        id: ExprId,
        hash: &mut Sha256,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        crate::lexer::check_cancel(cancel, 0)?;
        let node = self.script.arena().syntax(id)?;
        if let ExprKind::Group(inner) = node.kind() {
            return self.normalize_expression(*inner, hash, cancel);
        }
        part(hash, node.kind().label().as_bytes());
        match node.kind() {
            ExprKind::Literal(value) => part(
                hash,
                &orven_document::encode_value(value, orven_document::ValueLimits::default())?,
            ),
            ExprKind::DurationMillis(ms) => hash.update(ms.to_be_bytes()),
            ExprKind::Binding(name) => part(hash, name.as_bytes()),
            ExprKind::Path(path) => {
                hash.update([path.root() as u8]);
                hash.update((path.segments().len() as u64).to_be_bytes());
                for segment in path.segments() {
                    match segment {
                        PathSegment::Field(name) => {
                            hash.update([0]);
                            part(hash, name.as_str().as_bytes());
                        }
                        PathSegment::Index(index) => {
                            hash.update([1]);
                            hash.update(index.to_be_bytes());
                        }
                    }
                }
            }
            ExprKind::Unary { operator, operand } => {
                hash.update([*operator as u8]);
                self.normalize_expression(*operand, hash, cancel)?;
            }
            ExprKind::Binary {
                operator,
                left,
                right,
            } => {
                hash.update([*operator as u8]);
                self.normalize_expression(*left, hash, cancel)?;
                self.normalize_expression(*right, hash, cancel)?;
            }
            ExprKind::Call { function, argument } => {
                hash.update([*function as u8]);
                self.normalize_expression(*argument, hash, cancel)?;
            }
            ExprKind::Array(values) => {
                hash.update((values.len() as u64).to_be_bytes());
                for id in values {
                    self.normalize_expression(*id, hash, cancel)?;
                }
            }
            ExprKind::Object(fields) => {
                hash.update((fields.len() as u64).to_be_bytes());
                for field in fields {
                    part(hash, field.name().as_bytes());
                    self.normalize_expression(field.value(), hash, cancel)?;
                }
            }
            ExprKind::Group(_) => return Err(failure(ErrorCode::InvalidArgument)),
        }
        Ok(())
    }
}
