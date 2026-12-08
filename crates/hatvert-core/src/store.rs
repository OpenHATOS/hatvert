//! On-disk store for VMs that hatvert itself created.
//!
//! One directory per VM, named by its id:
//! `vm.json`, `disk.img` (sparse), `efi-vars`, `machine-id`, `status.json`
//! and `vm.pid`. The service writes `vm.json` and `disk.img`; the
//! `hatvert-vmhost` helper writes everything else.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::model::{Arch, BackendKind, HostId, Vm, VmId, VmSpec, VmState};

const GIB: u64 = 1024 * 1024 * 1024;
const MAX_NAME_LEN: usize = 40;

/// Where created VMs live.
pub fn root() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/hatvert/vms")
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"))
            .join("hatvert/vms")
    }
}

/// 1–40 characters, no path separators, no `..`, no control characters.
pub fn validate_name(name: &str) -> Result<()> {
    let bad = |why: &str| Err(Error::InvalidInput(format!("VM name {why}")));
    if name.is_empty() {
        return bad("can't be empty");
    }
    if name.chars().count() > MAX_NAME_LEN {
        return bad("can be at most 40 characters");
    }
    if name.contains(['/', '\\']) || name.contains("..") || name.chars().any(char::is_control) {
        return bad("can't contain slashes, `..` or control characters");
    }
    Ok(())
}

/// `<slug-of-name>-<6 hex chars>`; stable for the life of the VM.
pub fn new_id(name: &str) -> VmId {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let slug: String = if slug.is_empty() { "vm".to_owned() } else { slug.chars().take(30).collect() };
    let slug = slug.trim_end_matches('-');
    // RandomState is seeded randomly per instance, which is all we need here.
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    VmId(format!("{slug}-{:06x}", hasher.finish() & 0xff_ffff))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredVm {
    pub id: VmId,
    #[serde(skip)]
    pub dir: PathBuf,
    pub spec: VmSpec,
}

impl StoredVm {
    pub fn disk_path(&self) -> PathBuf {
        self.dir.join("disk.img")
    }
    pub fn efi_vars_path(&self) -> PathBuf {
        self.dir.join("efi-vars")
    }
    pub fn machine_id_path(&self) -> PathBuf {
        self.dir.join("machine-id")
    }
    pub fn status_path(&self) -> PathBuf {
        self.dir.join("status.json")
    }
    pub fn pid_path(&self) -> PathBuf {
        self.dir.join("vm.pid")
    }
}

/// Create a VM directory under `root`: a sparse `disk_gib` disk and `vm.json`
/// booting from `iso`. Fails on an invalid or already-used name.
pub fn create(
    root: &Path,
    name: &str,
    disk_gib: u64,
    cpus: u32,
    memory_mib: u64,
    iso: &Path,
) -> Result<StoredVm> {
    validate_name(name)?;
    std::fs::create_dir_all(root)?;
    if list(root)?.iter().any(|vm| vm.spec.name == name) {
        return Err(Error::InvalidInput(format!("a VM named `{name}` already exists")));
    }

    let id = new_id(name);
    let dir = root.join(&id.0);
    std::fs::create_dir(&dir)?;
    let mut vm = StoredVm {
        id,
        dir,
        spec: VmSpec {
            name: name.to_owned(),
            backend: BackendKind::AppleVirtualization,
            arch: Arch::host(),
            cpus,
            memory_mib,
            disk: String::new(),
            cdrom: Some(path_str(iso)?),
        },
    };
    vm.spec.disk = path_str(&vm.disk_path())?;

    let written = std::fs::File::create(vm.disk_path())
        .and_then(|f| f.set_len(disk_gib * GIB))
        .map_err(Error::from)
        .and_then(|()| Ok(std::fs::write(vm.dir.join("vm.json"), serde_json::to_vec_pretty(&vm)?)?));
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&vm.dir);
        return Err(e);
    }
    Ok(vm)
}

pub fn load(dir: &Path) -> Result<StoredVm> {
    let mut vm: StoredVm = serde_json::from_slice(&std::fs::read(dir.join("vm.json"))?)?;
    vm.dir = dir.to_owned();
    Ok(vm)
}

/// Every stored VM under `root`; a missing root is an empty store.
pub fn list(root: &Path) -> Result<Vec<Vm>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut vms: Vec<Vm> = entries
        .filter_map(|entry| load(&entry.ok()?.path()).ok())
        .map(|stored| {
            let alive = read_pid(&stored.dir).is_some_and(helper_alive);
            Vm {
                id: stored.id,
                host: HostId::local(),
                spec: stored.spec,
                state: if alive { VmState::Running } else { VmState::Stopped },
            }
        })
        .collect();
    vms.sort_by(|a, b| a.id.0.cmp(&b.id.0));
    Ok(vms)
}

/// What the helper reports about its VM, in `status.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum HelperStatus {
    Starting,
    Running,
    Failed { message: String },
}

/// Replace `status.json` atomically so readers never see a partial file.
pub fn write_status(dir: &Path, status: &HelperStatus) -> Result<()> {
    let tmp = dir.join("status.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(status)?)?;
    std::fs::rename(&tmp, dir.join("status.json"))?;
    Ok(())
}

pub fn read_status(dir: &Path) -> Option<HelperStatus> {
    serde_json::from_slice(&std::fs::read(dir.join("status.json")).ok()?).ok()
}

pub fn write_pid(dir: &Path, pid: u32) -> Result<()> {
    Ok(std::fs::write(dir.join("vm.pid"), pid.to_string())?)
}

pub fn read_pid(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join("vm.pid")).ok()?.trim().parse().ok()
}

/// File name of the per-VM helper executable.
pub const HELPER_NAME: &str = "hatvert-vmhost";

/// Is `pid` alive *and* a helper? After a reboot or pid wrap an unrelated
/// process can hold the recorded pid.
pub fn helper_alive(pid: u32) -> bool {
    pid_alive(pid) && exe_name(pid).as_deref() == Some(HELPER_NAME)
}

#[cfg(target_os = "macos")]
fn exe_name(pid: u32) -> Option<String> {
    let mut buf = [0u8; 4096]; // PROC_PIDPATHINFO_MAXSIZE
    let n = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let path = std::str::from_utf8(buf.get(..usize::try_from(n).ok().filter(|n| *n > 0)?)?).ok()?;
    Some(Path::new(path).file_name()?.to_str()?.to_owned())
}

#[cfg(not(target_os = "macos"))]
fn exe_name(pid: u32) -> Option<String> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    Some(exe.file_name()?.to_str()?.to_owned())
}

pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false; // kill(0, _) addresses our own process group
    }
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // Signal 0 only checks existence; EPERM still means the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

fn path_str(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| Error::InvalidInput(format!("path is not valid UTF-8: {}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::model::VmState;
    use std::os::unix::fs::MetadataExt;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn make(root: &Path, name: &str) -> Result<StoredVm> {
        create(root, name, 64, 4, 8192, Path::new("/isos/fedora.iso"))
    }

    #[test]
    fn rejects_bad_names() {
        for bad in ["", &"x".repeat(41), "a/b", "..", "a\\b", "a\0b"] {
            assert!(
                matches!(validate_name(bad), Err(Error::InvalidInput(_))),
                "{bad:?} should be rejected"
            );
        }
        for good in ["fedora", "My VM 2", &"x".repeat(40)] {
            assert!(validate_name(good).is_ok(), "{good:?} should be accepted");
        }
    }

    #[test]
    fn ids_are_slug_plus_six_hex() {
        let id = new_id("My VM!").0;
        let (slug, hex) = id.rsplit_once('-').unwrap();
        assert_eq!(slug, "my-vm");
        assert_eq!(hex.len(), 6);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(new_id("x"), new_id("x"));
    }

    #[test]
    fn create_makes_sparse_disk_and_vm_json() {
        let root = tempfile::tempdir().unwrap();
        let vm = make(root.path(), "fedora").unwrap();
        let meta = std::fs::metadata(vm.disk_path()).unwrap();
        assert_eq!(meta.len(), 64 * GIB);
        assert!(meta.blocks() * 512 < 1024 * 1024, "disk must be sparse");

        assert_eq!(vm.spec.name, "fedora");
        assert_eq!(vm.spec.backend, BackendKind::AppleVirtualization);
        assert_eq!((vm.spec.cpus, vm.spec.memory_mib), (4, 8192));
        assert_eq!(vm.spec.cdrom.as_deref(), Some("/isos/fedora.iso"));
        assert_eq!(vm.spec.disk, vm.disk_path().to_str().unwrap());
        assert_eq!(load(&vm.dir).unwrap(), vm);
    }

    #[test]
    fn duplicate_name_rejected_and_nothing_left_behind() {
        let root = tempfile::tempdir().unwrap();
        make(root.path(), "fedora").unwrap();
        assert!(matches!(make(root.path(), "fedora"), Err(Error::InvalidInput(_))));
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    /// A live process whose executable is named like the helper.
    fn fake_helper(dir: &Path) -> std::process::Child {
        let exe = dir.join(HELPER_NAME);
        std::fs::copy("/bin/sleep", &exe).unwrap();
        std::process::Command::new(&exe).arg("30").spawn().unwrap()
    }

    #[test]
    fn list_reports_stopped_without_pid_and_running_with_the_helper_alive() {
        let root = tempfile::tempdir().unwrap();
        let vm = make(root.path(), "fedora").unwrap();
        let listed = list(root.path()).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, vm.id);
        assert_eq!(listed[0].host, crate::model::HostId::local());
        assert_eq!(listed[0].state, VmState::Stopped);

        let bin = tempfile::tempdir().unwrap();
        let mut helper = fake_helper(bin.path());
        write_pid(&vm.dir, helper.id()).unwrap();
        assert_eq!(list(root.path()).unwrap()[0].state, VmState::Running);
        helper.kill().unwrap();
        helper.wait().unwrap();

        write_pid(&vm.dir, 0x7fff_fff0).unwrap(); // no such process
        assert_eq!(list(root.path()).unwrap()[0].state, VmState::Stopped);
    }

    #[test]
    fn a_recycled_pid_belonging_to_another_program_is_not_running() {
        let root = tempfile::tempdir().unwrap();
        let vm = make(root.path(), "fedora").unwrap();
        write_pid(&vm.dir, std::process::id()).unwrap(); // alive, but not the helper
        assert_eq!(list(root.path()).unwrap()[0].state, VmState::Stopped);
    }

    #[test]
    fn pid_zero_is_never_alive() {
        assert!(!pid_alive(0));
    }

    #[test]
    fn list_of_missing_root_is_empty() {
        let root = tempfile::tempdir().unwrap();
        assert!(list(&root.path().join("nope")).unwrap().is_empty());
    }

    #[test]
    fn status_roundtrip_and_missing_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_status(dir.path()), None);
        for s in [
            HelperStatus::Starting,
            HelperStatus::Running,
            HelperStatus::Failed { message: "no entitlement".into() },
        ] {
            write_status(dir.path(), &s).unwrap();
            assert_eq!(read_status(dir.path()), Some(s));
        }
    }
}
