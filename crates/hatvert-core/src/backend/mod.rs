//! Hypervisor backends.

pub mod apple;
pub mod qemu;

use async_trait::async_trait;

use crate::error::{Error, Result};
use crate::model::{BackendKind, Vm, VmId, VmSpec};
use crate::transport::{CommandSpec, Transport};

/// The operating system of a host, as far as hatvert cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostOs {
    MacOs,
    Linux,
    Other(String),
}

/// Ask a host which OS it runs (`uname -s`).
pub async fn detect_os(transport: &dyn Transport) -> Result<HostOs> {
    let out = transport.run(&CommandSpec::new("uname").arg("-s")).await?;
    Ok(match String::from_utf8_lossy(&out.stdout).trim() {
        "Darwin" => HostOs::MacOs,
        "Linux" => HostOs::Linux,
        other => HostOs::Other(other.to_owned()),
    })
}

/// The native backend for a host OS: Virtualization.framework on macOS, QEMU
/// on Linux.
pub fn backend_kind_for(os: &HostOs) -> Result<BackendKind> {
    match os {
        HostOs::MacOs => Ok(BackendKind::AppleVirtualization),
        HostOs::Linux => Ok(BackendKind::Qemu),
        HostOs::Other(name) => Err(Error::BackendUnavailable {
            backend: "native",
            reason: format!("no supported hypervisor for {name}"),
        }),
    }
}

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

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{ExitStatus, Output};

    use super::*;
    use crate::error::Error;
    use crate::transport::{CommandSpec, Transport};

    struct Uname(&'static str);

    #[async_trait]
    impl Transport for Uname {
        async fn run(&self, cmd: &CommandSpec) -> Result<Output> {
            assert_eq!(cmd.display(), "uname -s");
            Ok(Output {
                status: ExitStatus::from_raw(0),
                stdout: self.0.as_bytes().to_vec(),
                stderr: Vec::new(),
            })
        }
    }

    #[test]
    fn maps_os_to_backend() {
        assert_eq!(backend_kind_for(&HostOs::MacOs).unwrap(), BackendKind::AppleVirtualization);
        assert_eq!(backend_kind_for(&HostOs::Linux).unwrap(), BackendKind::Qemu);
        assert!(matches!(
            backend_kind_for(&HostOs::Other("FreeBSD".into())),
            Err(Error::BackendUnavailable { .. })
        ));
    }

    #[tokio::test]
    async fn detect_os_parses_uname() {
        assert_eq!(detect_os(&Uname("Darwin\n")).await.unwrap(), HostOs::MacOs);
        assert_eq!(detect_os(&Uname("Linux\n")).await.unwrap(), HostOs::Linux);
        assert_eq!(detect_os(&Uname("FreeBSD\n")).await.unwrap(), HostOs::Other("FreeBSD".into()));
    }
}
