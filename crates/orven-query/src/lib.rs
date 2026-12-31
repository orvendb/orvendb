mod diagnostic;
mod grammar;
mod lexer;
mod resource;
mod token;
pub use diagnostic::{ErrorCode, LanguageError, Span};
pub use grammar::{GRAMMAR_VERSION, Operation, TargetKind};
pub use lexer::{Lexed, lex};
pub use resource::{Identifier, ResourcePath};
pub use token::{Symbol, Token, TokenKind};

pub const MAXIMUM_SOURCE_BYTES: usize = 1_048_576;
pub const MAXIMUM_TOKENS: usize = 65_536;
