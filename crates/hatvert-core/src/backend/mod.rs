//! Hypervisor backends.

pub mod apple;
pub mod qemu;

use async_trait::async_trait;

use crate::error::Result;
use crate::model::{BackendKind, Vm, VmId, VmSpec};

/// Operations every hypervisor backend supports, against one host.
#[async_trait]
pub trait Hypervisor: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// Check that the backend can run on its host (binaries present, OS
    /// supported). Returns a short version or description string.
    async fn probe(&self) -> Result<String>;

    async fn list(&self) -> Result<Vec<Vm>>;
    async fn create(&self, spec: &VmSpec) -> Result<Vm>;
    async fn start(&self, id: &VmId) -> Result<()>;
    async fn stop(&self, id: &VmId) -> Result<()>;
    async fn delete(&self, id: &VmId) -> Result<()>;
}
