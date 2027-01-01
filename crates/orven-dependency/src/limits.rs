use crate::{DependencyError, DependencyGraphShape, DependencyValue};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyGraphLimits {
    pub maximum_depth: usize,
    pub maximum_nodes: usize,
    pub maximum_edges: usize,
    pub maximum_fan_out: usize,
    pub maximum_fan_in: usize,
    pub maximum_affected: usize,
}
impl Default for DependencyGraphLimits {
    fn default() -> Self {
        Self {
            maximum_depth: 32,
            maximum_nodes: 1024,
            maximum_edges: 4096,
            maximum_fan_out: 64,
            maximum_fan_in: 64,
            maximum_affected: 256,
        }
    }
}
impl DependencyGraphLimits {
    pub fn check_shape(self, shape: DependencyGraphShape) -> Result<(), DependencyError> {
        self.validate()?;
        if shape.nodes > self.maximum_nodes || shape.edges > self.maximum_edges {
            return Err(DependencyError::Limit);
        }
        if shape.maximum_fan_out > self.maximum_fan_out
            || shape.maximum_fan_in > self.maximum_fan_in
        {
            return Err(DependencyError::FanOut);
        }
        if shape.maximum_depth > self.maximum_depth {
            return Err(DependencyError::Depth);
        }
        Ok(())
    }
}
impl DependencyValue for DependencyGraphLimits {
    const FORMAT: &'static str = "ORVDEPGRAPHLIMITS1";
    fn validate(&self) -> Result<(), DependencyError> {
        if self.maximum_depth == 0
            || self.maximum_depth > 64
            || self.maximum_nodes < 2
            || self.maximum_nodes > 4096
            || self.maximum_edges == 0
            || self.maximum_edges > 8192
            || self.maximum_fan_out == 0
            || self.maximum_fan_out > 256
            || self.maximum_fan_in == 0
            || self.maximum_fan_in > 256
            || self.maximum_affected == 0
            || self.maximum_affected > 4096
        {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DependencyGraphConfiguration {
    pub limits: DependencyGraphLimits,
    pub revision: [u8; 16],
}
impl DependencyValue for DependencyGraphConfiguration {
    const FORMAT: &'static str = "ORVDEPGRAPHCONFIG1";
    fn validate(&self) -> Result<(), DependencyError> {
        self.limits.validate()?;
        if self.revision == [0; 16] {
            return Err(DependencyError::Invalid);
        }
        Ok(())
    }
}
