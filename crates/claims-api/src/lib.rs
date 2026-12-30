//! Types, operations and the `OpenAPI` 3.0 document of the `claims` service.

mod error;
mod openapi;
mod operations;
mod types;

pub use error::{ErrorCode, Problem};
pub use openapi::openapi_3_0;
pub use types::*;
