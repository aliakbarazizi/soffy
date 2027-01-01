//! Everything in Soffy that talks to the internet: keeping the encrypted vault
//! in the person's Google Drive, and noticing a newer release. It knows
//! nothing about windows or keychains; the apps hand those in.

use std::future::Future;
use std::pin::Pin;

mod http;
pub mod sync;
pub mod update;

/// What an async method of a trait object returns.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
