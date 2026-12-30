use orven_branch::BranchIdentity;
use orven_core::{Error, ErrorKind, identifier::TransactionId};
use orven_storage::AllocationOwner;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransactionIdentity {
    branch: BranchIdentity,
    id: TransactionId,
}

impl TransactionIdentity {
    pub fn generate(branch: BranchIdentity) -> orven_core::Result<Self> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| Error::with_source(ErrorKind::Io, error))?;
        let id = format!("tx_{:032x}", u128::from_be_bytes(bytes)).parse()?;
        Ok(Self { branch, id })
    }

    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }

    pub fn id(&self) -> &TransactionId {
        &self.id
    }

    pub fn allocation_owner(&self) -> AllocationOwner {
        AllocationOwner {
            transaction: self.id.clone(),
            scope: orven_core::scope::BranchScope {
                database: self.branch.database().clone(),
                branch: self.branch.id().clone(),
            },
        }
    }
}
