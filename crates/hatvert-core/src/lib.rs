//! Shared building blocks for the hatvert CLI, GUI and service.
//!
//! Layering, from the bottom up:
//!
//! - [`transport`]: *where* a command runs (this machine, or another over SSH).
//! - [`backend`]: *what* manages the VMs (QEMU, Apple Virtualization.framework).
//! - [`protocol`] / [`client`]: how the CLI and GUI talk to the service.

pub mod backend;
pub mod catalog;
pub mod client;
pub mod error;
pub mod images;
pub mod model;
pub mod protocol;
pub mod store;
#[cfg(any(test, feature = "testserver"))]
pub mod testserver;
pub mod transport;

pub use error::{Error, Result};
