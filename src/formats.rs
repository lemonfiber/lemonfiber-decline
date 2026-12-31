//! The files the core and the decline service hand each other in its configuration
//! directory, and the shapes they share: the certificates the media server's internal TLS
//! port may present and a token held only as its hash.

pub(crate) mod claim;
pub mod decline;
pub(crate) mod ending;

pub(crate) mod lock;
mod pins;
pub(crate) mod server;
mod shape;
mod token;
mod unreadable;
pub(crate) mod waiting;

pub use pins::Pins;
pub use token::TokenHash;
pub use unreadable::Unreadable;
