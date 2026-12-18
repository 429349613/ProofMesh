//! ProofMesh business rules and the storage interfaces they require.

use thiserror::Error;

pub mod auth;
pub mod collaboration;
pub mod creation;
pub mod credits;
pub mod notes;
pub mod planner;
pub mod policy;
pub mod tasks;
mod text;

pub type Result<T> = std::result::Result<T, Error>;

/// Only static, safe-to-return messages cross the service boundary.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("bearer token required")]
    Unauthorized,
    #[error("{0}")]
    Forbidden(&'static str),
    #[error("{0}")]
    NotFound(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("service under maintenance")]
    Maintenance,
    #[error("storage unavailable")]
    Storage,
    #[error("internal error")]
    Internal,
}
