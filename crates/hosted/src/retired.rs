//! The storage class of the TypeScript version. Cloudflare refuses a deployment without it while its objects exist.
//! It has no use and reads nothing. The migration v4 deletes it with its data, and then this file goes away.

use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

#[durable_object]
pub struct Account;

impl DurableObject for Account {
    fn new(_state: State, _env: Env) -> Self {
        Self
    }

    async fn fetch(&self, _request: Request) -> Result<Response> {
        Response::error("This version is retired", 410)
    }

    /// An old object can still have an alarm. It ends here.
    async fn alarm(&self) -> Result<Response> {
        Response::empty()
    }
}
