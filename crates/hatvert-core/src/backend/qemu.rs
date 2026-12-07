//! QEMU backend. Runs on any [`Transport`], so the same code drives QEMU on
//! this machine or on a remote host over SSH.

use async_trait::async_trait;

use crate::backend::Hypervisor;
use crate::error::{Error, Result};
use crate::model::{Arch, BackendKind, Vm, VmId, VmSpec};
use crate::transport::{CommandSpec, Transport};

pub struct QemuBackend<T: Transport> {
    transport: T,
    arch: Arch,
}

impl<T: Transport> QemuBackend<T> {
    pub fn new(transport: T, arch: Arch) -> Self {
        Self { transport, arch }
    }

    fn binary(&self) -> String {
        format!("qemu-system-{}", self.arch.qemu_suffix())
    }
}

/// The `qemu-system-*` invocation for `spec`. Pure, so it is unit-tested
/// without QEMU installed.
pub fn command_for(spec: &VmSpec) -> CommandSpec {
    let mut cmd = CommandSpec::new(format!("qemu-system-{}", spec.arch.qemu_suffix()))
        .args(["-name", spec.name.as_str()])
        .args(["-smp", &spec.cpus.to_string()])
        .args(["-m", &spec.memory_mib.to_string()])
        .args(["-drive", &format!("file={},if=virtio,format=qcow2", spec.disk)])
        .args(["-display", "none"])
        .arg("-daemonize");
    if let Some(cdrom) = &spec.cdrom {
        cmd = cmd.args(["-cdrom", cdrom.as_str()]);
    }
    cmd
}

#[async_trait]
impl<T: Transport> Hypervisor for QemuBackend<T> {
    fn kind(&self) -> BackendKind {
        BackendKind::Qemu
    }

    async fn probe(&self) -> Result<String> {
        let out = self
            .transport
            .run(&CommandSpec::new(self.binary()).arg("--version"))
            .await
            .map_err(|e| Error::BackendUnavailable {
                backend: "qemu",
                reason: e.to_string(),
            })?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned())
    }

    // QEMU has no VM registry of its own. These need a state directory on
    // the host (pidfiles, QMP sockets, per-VM config) before they can work.
    async fn list(&self) -> Result<Vec<Vm>> {
        Err(Error::NotImplemented("qemu list"))
    }

    async fn create(&self, _spec: &VmSpec) -> Result<Vm> {
        Err(Error::NotImplemented("qemu create"))
    }

    async fn start(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("qemu start"))
    }

    async fn stop(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("qemu stop"))
    }

    async fn delete(&self, _id: &VmId) -> Result<()> {
        Err(Error::NotImplemented("qemu delete"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_command_line() {
        let spec = VmSpec {
            name: "dev".into(),
            backend: BackendKind::Qemu,
            arch: Arch::Aarch64,
            cpus: 4,
            memory_mib: 4096,
            disk: "/vms/dev.qcow2".into(),
            cdrom: Some("/isos/debian.iso".into()),
        };
        let cmd = command_for(&spec);
        assert_eq!(cmd.program, "qemu-system-aarch64");
        assert!(cmd.args.windows(2).any(|w| w == ["-smp", "4"]));
        assert!(cmd.args.windows(2).any(|w| w == ["-cdrom", "/isos/debian.iso"]));
    }
}
