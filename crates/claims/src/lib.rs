//! `MergeFloor` claims: the pure rules of the claims service. It has no Worker, storage or network code.
//! Each function takes the time as a parameter, so the tests run natively.

pub mod error;
pub mod lease;
pub mod perm;
pub mod pr;
pub mod routes;
pub mod token;
