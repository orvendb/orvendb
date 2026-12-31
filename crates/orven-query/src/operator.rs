use crate::Symbol;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnaryOperator {
    Not,
    Negate,
    Positive,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BinaryOperator {
    Or,
    And,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
}
impl BinaryOperator {
    pub const fn from_symbol(symbol: Symbol) -> Option<Self> {
        Some(match symbol {
            Symbol::OrOr => Self::Or,
            Symbol::AndAnd => Self::And,
            Symbol::EqualEqual => Self::Equal,
            Symbol::NotEqual => Self::NotEqual,
            Symbol::Less => Self::Less,
            Symbol::LessEqual => Self::LessEqual,
            Symbol::Greater => Self::Greater,
            Symbol::GreaterEqual => Self::GreaterEqual,
            Symbol::Plus => Self::Add,
            Symbol::Minus => Self::Subtract,
            Symbol::Star => Self::Multiply,
            Symbol::Slash => Self::Divide,
            Symbol::Percent => Self::Remainder,
            _ => return None,
        })
    }
    pub const fn binding_power(self) -> (u8, u8) {
        let left = match self {
            Self::Or => 1,
            Self::And => 3,
            Self::Equal | Self::NotEqual => 5,
            Self::Less | Self::LessEqual | Self::Greater | Self::GreaterEqual => 7,
            Self::Add | Self::Subtract => 9,
            Self::Multiply | Self::Divide | Self::Remainder => 11,
        };
        (left, left + 1)
    }
}
