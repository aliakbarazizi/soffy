//! Soffy's core: the encrypted vault, its sync, and everything SSH. It knows
//! nothing about windows or web views; the desktop and mobile apps are thin
//! shells around it.

pub mod error;
pub mod events;
pub mod local;
pub mod ssh;
pub mod types;
pub mod vault;

pub use error::{AppError, Result};
