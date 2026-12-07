//! Apple Virtualization.framework backend.
//!
//! Virtualization.framework is only reachable from a process running on the
//! Mac that hosts the VM, so "remote" Apple hosts are driven by the
//! `hatvertd` service running on that Mac, not by shelling out over SSH.
//!
//! The framework bindings (likely the `objc2-virtualization` crate) belong
//! behind `cfg(target_os = "macos")` and are not wired up yet.

use async_trait::async_trait;

use crate::backend::Hypervisor;
use crate::error::{Error, Result};
use crate::model::{BackendKind, Vm, VmId, VmSpec};

#[derive(Debug, Default, Clone)]
pub struct AppleVirtualizationBackend;

#[async_trait]
impl Hypervisor for AppleVirtualizationBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::AppleVirtualization
    }

    async fn probe(&self) -> Result<String> {
        if cfg!(target_os = "macos") {
            Ok("Virtualization.framework (macOS)".to_owned())
        } else {
            Err(Error::BackendUnavailable {
                backend: "apple-virtualization",
                reason: "requires a macOS host".to_owned(),
            })
        }
    }

    async fn list(&self) -> Result<Vec<Vm>> {
        Err(Error::NotImplemented("apple-virtualization list"))
    }

    async fn create(&self, _spec: &VmSpec) -> Result<Vm> {
        Err(Error::NotImplemented("apple-virtualization create"))
    }

    async fn start(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("apple-virtualization start"))
    }

    async fn stop(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("apple-virtualization stop"))
    }

    async fn delete(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("apple-virtualization delete"))
    }
}
