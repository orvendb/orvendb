use crate::{ExprArena, ExprId, LanguageError};
pub struct StateTransitionCall {
    pub id: ExprId,
    pub action: ExprId,
    pub if_revision: ExprId,
    pub if_state_revision: ExprId,
    pub request_id: Option<ExprId>,
}
impl ExprArena {
    pub(crate) fn state_transition_call(
        &self,
        root: ExprId,
    ) -> Result<StateTransitionCall, LanguageError> {
        self.arguments(
            root,
            &["id", "action", "ifRevision", "ifStateRevision", "requestId"],
        )?;
        let id = self.required(root, "id")?;
        if !self.binding(id)? {
            self.string_value(id)?
                .parse::<orven_core::RecordId>()
                .map_err(|_| self.invalid(id))?;
        }
        let action = self.required(root, "action")?;
        self.index_name(action)?;
        let if_revision = self.required(root, "ifRevision")?;
        self.revision(if_revision)?;
        let if_state_revision = self.required(root, "ifStateRevision")?;
        self.revision(if_state_revision)?;
        let request_id = self.argument(root, "requestId")?;
        if let Some(id) = request_id {
            self.index_name(id)?;
        }
        Ok(StateTransitionCall {
            id,
            action,
            if_revision,
            if_state_revision,
            request_id,
        })
    }
}
