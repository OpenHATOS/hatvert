//! Apple Virtualization.framework backend.
//!
//! Virtualization.framework only lets a process control VMs it created
//! itself, so hatvert cannot enumerate VMs owned by other apps through the
//! API. Instead [`AppleVirtualizationBackend::list`] *discovers* running VMs
//! from the process table, by recognising the known launchers (Docker
//! Desktop's `com.docker.virtualization`, and `vfkit`, which Podman uses) and
//! reading CPU, memory and disk from their command lines. Discovered VMs are
//! read-only: lifecycle operations need hatvert to own the VM, which is not
//! built yet.
//!
//! Because discovery only runs `ps`, it works over any [`Transport`], so a
//! remote Mac can be listed over SSH.

use async_trait::async_trait;

use crate::backend::Hypervisor;
use crate::error::{Error, Result};
use crate::model::{Arch, BackendKind, HostId, Vm, VmId, VmSpec, VmState};
use crate::transport::{CommandSpec, Transport};

pub struct AppleVirtualizationBackend<T: Transport> {
    transport: T,
    host: HostId,
}

impl<T: Transport> AppleVirtualizationBackend<T> {
    pub fn new(transport: T, host: HostId) -> Self {
        Self { transport, host }
    }
}

#[async_trait]
impl<T: Transport> Hypervisor for AppleVirtualizationBackend<T> {
    fn kind(&self) -> BackendKind {
        BackendKind::AppleVirtualization
    }

    async fn probe(&self) -> Result<String> {
        let out = self
            .transport
            .run(&CommandSpec::new("uname").arg("-s"))
            .await?;
        let os = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if os == "Darwin" {
            Ok("Virtualization.framework (macOS)".to_owned())
        } else {
            Err(Error::BackendUnavailable {
                backend: "apple-virtualization",
                reason: format!("requires a macOS host, found {os}"),
            })
        }
    }

    async fn list(&self) -> Result<Vec<Vm>> {
        // `ww` stops ps truncating long command lines; `pid=,args=` drops the header.
        let out = self
            .transport
            .run(&CommandSpec::new("ps").args(["-axww", "-o", "pid=,args="]))
            .await?;
        Ok(discover(&String::from_utf8_lossy(&out.stdout), &self.host))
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

/// Find VMs in `ps -axww -o pid=,args=` output.
///
/// Arguments are split on whitespace, so a VM whose paths contain spaces is
/// reported with a truncated disk path rather than skipped.
pub fn discover(ps_output: &str, host: &HostId) -> Vec<Vm> {
    ps_output
        .lines()
        .filter_map(|line| parse_line(line.trim_start(), host))
        .collect()
}

fn parse_line(line: &str, host: &HostId) -> Option<Vm> {
    let mut tokens = line.split_whitespace();
    let pid = tokens.next()?;
    let program = tokens.next()?;
    let args: Vec<&str> = tokens.collect();

    let (launcher, cpus, memory_mib, disk) = match program.rsplit('/').next()? {
        "vfkit" => (
            "vfkit",
            flag(&args, "--cpus")?,
            flag(&args, "--memory")?,
            vfkit_disk(&args),
        ),
        "com.docker.virtualization" => (
            "docker-desktop",
            flag(&args, "--cpus")?,
            flag(&args, "--memoryMiB")?,
            flag_str(&args, "--disk").map(str::to_owned),
        ),
        _ => return None,
    };

    let disk = disk.unwrap_or_default();
    let name = match launcher {
        "docker-desktop" => "docker-desktop".to_owned(),
        _ => file_stem(&disk).unwrap_or_else(|| launcher.to_owned()),
    };

    Some(Vm {
        id: VmId(format!("{launcher}-{pid}")),
        host: host.clone(),
        spec: VmSpec {
            name,
            backend: BackendKind::AppleVirtualization,
            arch: Arch::host(),
            cpus: cpus as u32,
            memory_mib,
            disk,
            cdrom: None,
        },
        state: VmState::Running,
    })
}

fn flag_str<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1])
}

fn flag(args: &[&str], name: &str) -> Option<u64> {
    flag_str(args, name)?.parse().ok()
}

/// First `--device virtio-blk,path=...` argument.
fn vfkit_disk(args: &[&str]) -> Option<String> {
    args.windows(2)
        .filter(|w| w[0] == "--device")
        .find_map(|w| w[1].strip_prefix("virtio-blk,path="))
        .map(|rest| rest.split(',').next().unwrap_or(rest).to_owned())
}

fn file_stem(path: &str) -> Option<String> {
    let file = path.rsplit('/').next()?;
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    (!stem.is_empty()).then(|| stem.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = "\
    1 /sbin/launchd
 3750 /Applications/Docker.app/Contents/MacOS/com.docker.virtualization --kernel /k --boot /b.img --disk /Users/x/Docker.raw --networkType gvisor --cpus 12 --memoryMiB 16640 --console-log /l
 3772 /System/Library/Frameworks/Virtualization.framework/Versions/A/XPCServices/com.apple.Virtualization.VirtualMachine.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine
 4242 /opt/podman/bin/vfkit --cpus 6 --memory 2048 --bootloader efi,variable-store=/v,create --device virtio-blk,path=/m/podman-machine-default-arm64.raw --device virtio-rng
";

    #[test]
    fn discovers_known_launchers_only() {
        let vms = discover(PS, &HostId::local());
        assert_eq!(vms.len(), 2);

        assert_eq!(vms[0].id.0, "docker-desktop-3750");
        assert_eq!(vms[0].spec.name, "docker-desktop");
        assert_eq!((vms[0].spec.cpus, vms[0].spec.memory_mib), (12, 16640));
        assert_eq!(vms[0].spec.disk, "/Users/x/Docker.raw");

        assert_eq!(vms[1].id.0, "vfkit-4242");
        assert_eq!(vms[1].spec.name, "podman-machine-default-arm64");
        assert_eq!((vms[1].spec.cpus, vms[1].spec.memory_mib), (6, 2048));
        assert_eq!(vms[1].state, VmState::Running);
    }

    #[test]
    fn ignores_launcher_without_resources() {
        assert!(discover("99 /opt/podman/bin/vfkit --version\n", &HostId::local()).is_empty());
    }
}
