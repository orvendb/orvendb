use crate::DocumentError;

#[derive(Clone, Copy, Debug)]
pub struct ValueLimits {
    pub maximum_bytes: usize,
    pub maximum_depth: usize,
    pub maximum_nodes: usize,
    pub maximum_fields: usize,
    pub maximum_array_entries: usize,
    pub maximum_string_bytes: usize,
    pub maximum_binary_bytes: usize,
    pub maximum_working_bytes: usize,
}
impl Default for ValueLimits {
    fn default() -> Self {
        Self {
            maximum_bytes: 1_048_576,
            maximum_depth: 64,
            maximum_nodes: 65_536,
            maximum_fields: 1024,
            maximum_array_entries: 65_536,
            maximum_string_bytes: 1_048_576,
            maximum_binary_bytes: 1_048_576,
            maximum_working_bytes: 16_777_216,
        }
    }
}
impl ValueLimits {
    pub fn validate(self) -> Result<(), DocumentError> {
        if self.maximum_bytes == 0
            || self.maximum_bytes > 16_777_216
            || self.maximum_depth == 0
            || self.maximum_depth > 64
            || self.maximum_nodes == 0
            || self.maximum_nodes > 65_536
            || self.maximum_fields == 0
            || self.maximum_fields > 4096
            || self.maximum_array_entries == 0
            || self.maximum_array_entries > 65_536
            || self.maximum_string_bytes > 16_777_216
            || self.maximum_binary_bytes > 16_777_216
            || self.maximum_working_bytes == 0
            || self.maximum_working_bytes > 67_108_864
        {
            return Err(DocumentError::Limit);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ValueFootprint {
    pub encoded_bytes: usize,
    pub nodes: usize,
    pub depth: usize,
    pub estimated_memory_bytes: usize,
}
impl ValueFootprint {
    pub(crate) fn checked(mut self, limits: ValueLimits) -> Result<Self, DocumentError> {
        limits.validate()?;
        self.estimated_memory_bytes = self
            .encoded_bytes
            .saturating_mul(2)
            .saturating_add(self.nodes.saturating_mul(128));
        if self.encoded_bytes > limits.maximum_bytes
            || self.nodes > limits.maximum_nodes
            || self.depth > limits.maximum_depth
            || self.estimated_memory_bytes > limits.maximum_working_bytes
        {
            return Err(DocumentError::Limit);
        }
        Ok(self)
    }
}
