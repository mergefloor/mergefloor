//! The client of the `MergeFloor` claims service: the git push proxy that asks it before each push.

pub mod error;
pub mod gate;
pub mod packet;
pub mod proxy;
