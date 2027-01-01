//! The encrypted store: hosts, keys, snippets and port forwards in one file
//! that only the master passphrase opens.

pub mod crypto;
pub mod merge;
pub mod records;
pub mod sshconfig;
pub mod store;

pub use store::{ChangeOrigin, KeyCache, NoKeyCache, VaultEvent, VaultStore};
