//! Create-VM jobs: make sure the installer ISO is cached, create the VM
//! directory, start the `hatvert-vmhost` helper and wait for it to report.
//! Jobs live in memory only; a restarted service forgets them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hatvert_core::backend::{backend_kind_for, detect_os};
use hatvert_core::catalog::{self, ImageSource};
use hatvert_core::error::{Error, Result};
use hatvert_core::images::{self, Phase};
use hatvert_core::model::{BackendKind, HostId, Vm, VmState};
use hatvert_core::protocol::{CreateVmRequest, JobStatus};
use hatvert_core::store::{self, HelperStatus};
use hatvert_core::transport::LocalTransport;
use tokio::process::Command;

const HELPER_TIMEOUT: Duration = Duration::from_secs(60);

/// Where a job reads and writes things. Fields are public so tests can point
/// them at temp directories and a fake helper.
#[derive(Clone)]
pub struct JobEnv {
    pub cache_dir: PathBuf,
    pub store_root: PathBuf,
    /// The `hatvert-vmhost` executable.
    pub helper: PathBuf,
    /// Replaces the catalog's download URLs. For tests only.
    pub source_override: Option<ImageSource>,
}

impl JobEnv {
    /// The real locations: the user's cache and store, and the helper that sits
    /// next to this executable.
    pub fn from_system() -> Self {
        let helper = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("hatvert-vmhost")))
            .unwrap_or_else(|| PathBuf::from("hatvert-vmhost"));
        Self {
            cache_dir: images::cache_dir(),
            store_root: store::root(),
            helper,
            source_override: None,
        }
    }
}

#[derive(Clone, Default)]
pub struct Jobs {
    statuses: Arc<Mutex<HashMap<String, JobStatus>>>,
    next: Arc<AtomicU64>,
}

impl Jobs {
    pub fn get(&self, id: &str) -> Option<JobStatus> {
        self.statuses.lock().unwrap().get(id).cloned()
    }

    fn set(&self, id: &str, status: JobStatus) {
        self.statuses.lock().unwrap().insert(id.to_owned(), status);
    }

    /// Validate `req`, then run the create flow in the background. Returns the
    /// job id, or why the request was refused (before anything is downloaded).
    pub async fn start(&self, req: CreateVmRequest, env: JobEnv) -> Result<String> {
        let image = catalog::find(&req.image_id)
            .ok_or_else(|| Error::InvalidInput(format!("unknown image `{}`", req.image_id)))?;
        validate(&req)?;
        if store::list(&env.store_root)?.iter().any(|vm| vm.spec.name == req.name) {
            return Err(Error::InvalidInput(format!("a VM named `{}` already exists", req.name)));
        }
        let os = detect_os(&LocalTransport).await?;
        if backend_kind_for(&os)? != BackendKind::AppleVirtualization {
            return Err(Error::NotImplemented("create VM on this host"));
        }

        let id = format!("job-{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        self.set(&id, JobStatus::Downloading { done: 0, total: 0 });
        let source = env.source_override.clone().unwrap_or_else(|| image.source());
        let (jobs, job_id) = (self.clone(), id.clone());
        tokio::spawn(async move {
            let status = match execute(&jobs, &job_id, &req, &source, &env).await {
                Ok(vm) => JobStatus::Running { vm },
                Err(message) => JobStatus::Failed { message },
            };
            jobs.set(&job_id, status);
        });
        Ok(id)
    }
}

fn validate(req: &CreateVmRequest) -> Result<()> {
    store::validate_name(&req.name)?;
    let bad = |what: &str| Err(Error::InvalidInput(what.to_owned()));
    if !(8..=2048).contains(&req.disk_gib) {
        return bad("disk size must be between 8 and 2048 GiB");
    }
    if req.cpus == 0 {
        return bad("a VM needs at least 1 CPU");
    }
    if req.memory_mib < 2048 {
        return bad("a VM needs at least 2048 MiB of memory");
    }
    Ok(())
}

async fn execute(
    jobs: &Jobs,
    id: &str,
    req: &CreateVmRequest,
    source: &ImageSource,
    env: &JobEnv,
) -> std::result::Result<Vm, String> {
    let iso = images::ensure_cached(source, &env.cache_dir, |phase, done, total| {
        jobs.set(
            id,
            match phase {
                Phase::Downloading => JobStatus::Downloading { done, total },
                Phase::Verifying => JobStatus::Verifying,
            },
        );
    })
    .await
    .map_err(|e| e.to_string())?;

    jobs.set(id, JobStatus::Starting);
    let stored = store::create(&env.store_root, &req.name, req.disk_gib, req.cpus, req.memory_mib, &iso)
        .map_err(|e| e.to_string())?;

    let started = start_helper(&env.helper, &stored.dir).await;
    if let Err(message) = started {
        // The VM never ran; remove it so the name can be used again.
        let _ = std::fs::remove_dir_all(&stored.dir);
        return Err(message);
    }
    Ok(Vm {
        id: stored.id,
        host: HostId::local(),
        spec: stored.spec,
        state: VmState::Running,
    })
}

/// Spawn the helper detached from this process (its own session, so it
/// survives a service restart) and wait for it to report running or failed.
async fn start_helper(helper: &Path, dir: &Path) -> std::result::Result<(), String> {
    let mut command = Command::new(helper);
    command
        .arg("--vm-dir")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and allocates nothing.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("can't start the VM helper at {}: {e}", helper.display()))?;

    let deadline = tokio::time::Instant::now() + HELPER_TIMEOUT;
    loop {
        match store::read_status(dir) {
            Some(HelperStatus::Running) => return Ok(()),
            Some(HelperStatus::Failed { message }) => return Err(message),
            Some(HelperStatus::Starting) | None => {}
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                return Err(match store::read_status(dir) {
                    Some(HelperStatus::Failed { message }) => message,
                    _ => format!("the VM helper exited ({status}) before reporting"),
                });
            }
            Ok(None) => {}
            Err(e) => return Err(format!("lost track of the VM helper: {e}")),
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.start_kill();
            return Err("the VM helper did not report within 60 seconds".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatvert_core::catalog::ImageSource;
    use hatvert_core::protocol::{CreateVmRequest, JobStatus};
    use hatvert_core::testserver::{Route, TestServer};
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Duration;

    const ISO: &[u8] = &[7u8; 50_000];

    struct Fixture {
        _tmp: tempfile::TempDir,
        server: TestServer,
        env: JobEnv,
    }

    fn script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// `helper_body` is a shell script; `$2` is the VM directory.
    async fn fixture(helper_body: &str) -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let hex: String = Sha256::digest(ISO).iter().map(|b| format!("{b:02x}")).collect();
        let server = TestServer::start(vec![
            ("/test.iso", Route::Body(ISO.to_vec())),
            ("/CHECKSUM", Route::Body(format!("SHA256 (test.iso) = {hex}\n").into_bytes())),
        ])
        .await;
        let helper = script(tmp.path(), "helper.sh", helper_body);
        let env = JobEnv {
            cache_dir: tmp.path().join("cache"),
            store_root: tmp.path().join("vms"),
            helper,
            source_override: Some(ImageSource {
                iso_url: server.url("/test.iso"),
                checksum_url: server.url("/CHECKSUM"),
                filename: "test.iso".into(),
            }),
        };
        Fixture { _tmp: tmp, server, env }
    }

    const RUNNING_HELPER: &str = r#"echo '{"state":"running"}' > "$2/status.json"; exec sleep 5"#;

    fn request(name: &str) -> CreateVmRequest {
        CreateVmRequest {
            image_id: "fedora-workstation".into(),
            name: name.into(),
            disk_gib: 8,
            cpus: 2,
            memory_mib: 2048,
        }
    }

    async fn wait_done(jobs: &Jobs, id: &str) -> JobStatus {
        for _ in 0..200 {
            let status = jobs.get(id).expect("job exists");
            if status.is_terminal() {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("job {id} did not finish: {:?}", jobs.get(id));
    }

    #[tokio::test]
    async fn rejects_bad_requests_before_downloading() {
        let f = fixture(RUNNING_HELPER).await;
        let jobs = Jobs::default();
        let bad: Vec<CreateVmRequest> = vec![
            CreateVmRequest { image_id: "nope".into(), ..request("a") },
            request(""),
            request(&"x".repeat(41)),
            request("a/b"),
            request(".."),
            CreateVmRequest { disk_gib: 7, ..request("a") },
            CreateVmRequest { disk_gib: 2049, ..request("a") },
            CreateVmRequest { cpus: 0, ..request("a") },
            CreateVmRequest { memory_mib: 2047, ..request("a") },
        ];
        for req in bad {
            let err = jobs.start(req.clone(), f.env.clone()).await;
            assert!(err.is_err(), "{req:?} should be rejected");
        }
        assert_eq!(f.server.hits("GET", "/test.iso"), 0);
        assert_eq!(f.server.hits("HEAD", "/test.iso"), 0);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn duplicate_name_rejected_up_front() {
        let f = fixture(RUNNING_HELPER).await;
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        assert!(matches!(wait_done(&jobs, &id).await, JobStatus::Running { .. }));
        assert!(jobs.start(request("fedora"), f.env.clone()).await.is_err());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn happy_path_reaches_running_with_the_vm() {
        let f = fixture(RUNNING_HELPER).await;
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        let JobStatus::Running { vm } = wait_done(&jobs, &id).await else { panic!("not running") };
        assert_eq!(vm.spec.name, "fedora");
        assert_eq!((vm.spec.cpus, vm.spec.memory_mib), (2, 2048));
        assert!(f.env.cache_dir.join("test.iso").exists());
        assert!(f.env.store_root.join(&vm.id.0).join("vm.json").exists());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn missing_helper_fails_with_path_in_message() {
        let mut f = fixture(RUNNING_HELPER).await;
        f.env.helper = "/no/such/hatvert-vmhost".into();
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        let JobStatus::Failed { message } = wait_done(&jobs, &id).await else { panic!("not failed") };
        assert!(message.contains("/no/such/hatvert-vmhost"), "{message}");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn helper_reporting_failure_fails_the_job_with_its_message() {
        let f = fixture(
            r#"echo '{"state":"failed","message":"no entitlement"}' > "$2/status.json"; exit 1"#,
        )
        .await;
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        let JobStatus::Failed { message } = wait_done(&jobs, &id).await else { panic!("not failed") };
        assert!(message.contains("no entitlement"), "{message}");
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn helper_exiting_silently_fails_the_job() {
        let f = fixture("exit 3").await;
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        let JobStatus::Failed { message } = wait_done(&jobs, &id).await else { panic!("not failed") };
        assert!(message.contains("exited"), "{message}");
    }

    #[tokio::test]
    async fn unknown_job_id_is_none() {
        assert!(Jobs::default().get("job-999").is_none());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn two_jobs_for_the_same_iso_download_it_once() {
        let f = fixture(RUNNING_HELPER).await;
        let jobs = Jobs::default();
        let a = jobs.start(request("one"), f.env.clone()).await.unwrap();
        let b = jobs.start(request("two"), f.env.clone()).await.unwrap();
        assert!(matches!(wait_done(&jobs, &a).await, JobStatus::Running { .. }));
        assert!(matches!(wait_done(&jobs, &b).await, JobStatus::Running { .. }));
        assert_eq!(f.server.hits("GET", "/test.iso"), 1);
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn failed_start_removes_the_vm_directory_so_the_name_can_be_reused() {
        let f = fixture(
            r#"echo '{"state":"failed","message":"boom"}' > "$2/status.json"; exit 1"#,
        )
        .await;
        let jobs = Jobs::default();
        let id = jobs.start(request("fedora"), f.env.clone()).await.unwrap();
        assert!(matches!(wait_done(&jobs, &id).await, JobStatus::Failed { .. }));
        assert_eq!(std::fs::read_dir(&f.env.store_root).unwrap().count(), 0);
        assert!(jobs.start(request("fedora"), f.env.clone()).await.is_ok());
    }
}
