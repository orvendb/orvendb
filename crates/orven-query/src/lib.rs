mod diagnostic;
mod grammar;
mod token;
pub use diagnostic::{ErrorCode, LanguageError, Span};
pub use grammar::{GRAMMAR_VERSION, Operation, TargetKind};
pub use token::{Symbol, Token, TokenKind};

pub const MAXIMUM_SOURCE_BYTES: usize = 1_048_576;
pub const MAXIMUM_TOKENS: usize = 65_536;
