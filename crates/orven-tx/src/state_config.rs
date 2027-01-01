use crate::{
    Transaction, TransactionError,
    state_storage::{check_id, machine_key, state_root, version_key},
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_state::{
    StateError, StateMachineDefinition, StateMachineId, StateMachineVersion, StateValue,
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateOperation {
    MigrateState,
    PreviewDefinition,
    ApplyValidity,
    ExecuteTransition,
    RequireCapability,
    ReadIndexed,
    ReadDependency,
    CheckTransition,
    Retire,
    Configure,
    ReadDefinition,
}
#[derive(Clone, Debug)]
pub struct StateRequirement {
    pub destination: Option<orven_state::StateMachineBinding>,
    pub validity: Option<orven_state::StateValidityEffect>,
    pub transition: Option<orven_state::StateTransitionId>,
    pub binding: Option<orven_state::StateMachineBinding>,
    pub target: Option<orven_dependency::DependencyRecord>,
    pub document_revision: Option<Revision>,
    pub state_revision: Option<Revision>,
    pub capability: Option<orven_state::StateCapability>,
    pub dependency: Option<orven_dependency::DependencyId>,
    pub indexed: Option<orven_dependency::DependencyIndexedSource>,
    pub operation: StateOperation,
    pub branch: orven_branch::BranchIdentity,
    pub machine: StateMachineId,
    pub record: Option<orven_dependency::DependencyRecord>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn authorize_state(
        &self,
        operation: StateOperation,
        id: &StateMachineId,
        record: Option<&orven_dependency::DependencyRecord>,
        authorize: &mut dyn FnMut(&StateRequirement) -> bool,
    ) -> Result<(), TransactionError> {
        self.check_document_database()?;
        check_id(id, self.identity().branch())?;
        if !authorize(&StateRequirement {
            destination: None,
            validity: None,
            transition: None,
            binding: None,
            target: record.cloned(),
            document_revision: None,
            state_revision: None,
            capability: None,
            dependency: None,
            indexed: None,
            operation,
            branch: self.identity().branch().clone(),
            machine: id.clone(),
            record: record.cloned(),
        }) {
            return Err(StateError::Denied.into());
        }
        Ok(())
    }
    pub(crate) fn validate_state_definition_types(
        &mut self,
        definition: &StateMachineDefinition,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        definition.validate()?;
        let fields: Vec<_> = definition
            .transitions
            .iter()
            .flat_map(|t| &t.guard.all)
            .filter_map(|c| match c {
                orven_state::StateGuardClause::Field(f) => Some(f),
                _ => None,
            })
            .collect();
        if fields.is_empty() {
            return Ok(());
        }
        let schema = self
            .active_schema(&definition.id.collection()?, cancel)?
            .ok_or(StateError::Invalid)?;
        for field in fields {
            cancel.check()?;
            if field.path.len() != 1 {
                return Err(StateError::Invalid.into());
            }
            let name = field.path.first().ok_or(StateError::Invalid)?;
            let declared = schema
                .definition()
                .fields()
                .get(name)
                .ok_or(StateError::Invalid)?;
            if declared.kind.label() != field.kind.label() {
                return Err(StateError::Invalid.into());
            }
        }
        Ok(())
    }
    pub(crate) fn validate_state_definitions(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let root = state_root("versions")?;
        let scope = crate::dependency_scope(self.identity().branch())?;
        let definitions = self
            .writes
            .iter()
            .filter(|w| w.root == root)
            .map(|w| {
                let bytes = w.after().ok_or(StateError::Invalid)?;
                StateMachineVersion::decode_in_scope(bytes, scope.clone())
            })
            .collect::<Result<Vec<_>, _>>()?;
        for version in definitions {
            self.validate_state_definition_types(&version.definition, cancel)?;
        }
        Ok(())
    }
    pub fn configure_state_machine(
        mut self,
        definition: StateMachineDefinition,
        expected: Option<Revision>,
        authorize: &mut dyn FnMut(&StateRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, StateMachineVersion), TransactionError> {
        definition.validate()?;
        self.authorize_state(StateOperation::Configure, &definition.id, None, authorize)?;
        let collection = definition.id.collection()?;
        self.document_metadata(&collection, cancel)?;
        self.validate_state_definition_types(&definition, cancel)?;
        if self
            .state_machine(&collection, cancel)?
            .is_some_and(|v| v.definition.id != definition.id)
        {
            return Err(StateError::Conflict.into());
        }
        let latest = self.state_binding("latest", &machine_key(&definition.id)?, cancel)?;
        if latest.as_ref().map(|v| v.policy.revision()) != expected {
            return Err(StateError::Conflict.into());
        }
        let version = match latest {
            Some(binding) => {
                if binding.id != definition.id {
                    return Err(StateError::Encoding.into());
                }
                let old = self
                    .state_machine_version(&binding.id, binding.policy.version(), cancel)?
                    .ok_or(StateError::Encoding)?;
                if old.binding() != binding {
                    return Err(StateError::Encoding.into());
                }
                old.replacement(definition, crate::catalog::catalog_revision()?)?
            }
            None => StateMachineVersion::new(definition, crate::catalog::catalog_revision()?)?,
        };
        if self
            .state_machine_version(&version.definition.id, version.policy.version(), cancel)?
            .is_some()
        {
            return Err(StateError::Conflict.into());
        }
        let binding = version.binding().encode()?;
        self.stage_internal(
            &state_root("versions")?,
            &version_key(&version.definition.id, version.policy.version())?,
            Some(&version.encode()?),
            cancel,
        )?;
        self.stage_internal(
            &state_root("latest")?,
            &machine_key(&version.definition.id)?,
            Some(&binding),
            cancel,
        )?;
        self.stage_internal(
            &state_root("active")?,
            collection.as_str().as_bytes(),
            Some(&binding),
            cancel,
        )?;
        Ok((self, version))
    }
}
