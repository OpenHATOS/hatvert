# Create a VM from the GUI (Fedora Workstation, macOS first)

Status: draft for approval.

## Intent

hatvert should make "I want a new Linux desktop VM" a few clicks: press **New VM**, pick an OS from a list, answer a handful of questions, and watch a VM boot from the installer. No ISO hunting, no config files. Today hatvert can only *list* VMs that other apps started; this is the first feature that makes hatvert the owner of a VM.

The first target is **Fedora Workstation Live** on this Apple Silicon Mac. The OS list has one entry for now; the design must make adding more entries a catalog change, not a rewrite.

## Goals

- One flow in the GUI: New VM → OS pick, name, disk size (CPU and RAM prefilled) → progress → a VM window showing the Fedora installer.
- ISO is downloaded only if it isn't already cached, verified against Fedora's published SHA-256, and reused on later VMs.
- The backend is chosen from the host OS, not by the user: macOS → Virtualization.framework, Linux → QEMU. The user never picks a hypervisor.
- A VM hatvert creates keeps running if the GUI closes or `hatvertd` restarts.
- Created VMs show up in the same VM list as the discovered ones (Docker Desktop, Podman).

## Non-goals (for this round)

- Advanced options (network modes, extra disks, shared folders, custom kernels, GPU settings). Defaults only; the data model leaves room for them.
- Operating systems other than Fedora Workstation; x86_64 guests; Intel Macs.
- The Linux/QEMU create path. The backend selection exists and returns "not implemented" for Linux hosts.
- Remote hosts. Create runs on the local host only.
- Stop, delete, snapshot and eject-the-ISO controls. (The ISO stays attached on every boot until an eject feature exists; during install that is what the user wants.)
- GPG verification of Fedora's CHECKSUM file.

## Anti-goals

- Never leave a half-downloaded ISO that later looks valid.
- Never make the user choose between technical options just to get a first VM.
- Don't tie VM lifetime to the GUI window or the service process.

## Constraints

- Virtualization.framework only runs a VM inside the process that created it, and that process needs the `com.apple.security.virtualization` entitlement. An unsigned binary fails at start.
- A VM display needs an AppKit window in the user's login session; `hatvertd` is a background launchd agent.
- New crates must resolve under the machine's 5-day publish-age policy (`~/.cargo/config.toml`). Don't override it.
- Existing structure stays: `hatvert-core` holds shared logic; GUI and CLI are thin clients of the service over the JSON-lines protocol on `127.0.0.1:7878`.

## Approaches considered

1. **Per-VM helper process (chosen).** A new macOS-only crate/binary, `hatvert-vmhost`, owns one VM and shows its window. The service spawns it. VMs survive GUI and service restarts; entitlement applies to one small binary. Cost: a fifth crate and a spawn/lifecycle protocol.
2. VM inside `hatvertd`. Fewer parts, but a background agent has to own windows, and restarting the service kills every VM.
3. Shell out to `vfkit`. Fastest, but depends on an app the user didn't choose (installed with Podman), against "use what's native".

The user chose option 1.

## Design

### Components

- **`hatvert-core::catalog`**: the OS list. An entry has `id`, display name, version, arch, ISO URL, and checksum-file URL. First entry: `fedora-workstation` (release 45, aarch64). Verified on 2026-12-07 under `https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Workstation/aarch64/iso/`: `Fedora-Workstation-Live-45-1.4.aarch64.iso` (2,987,100,160 bytes) and `Fedora-Workstation-45-1.4-aarch64-CHECKSUM`. The CHECKSUM file is PGP clear-signed text; the parser reads the line `SHA256 (<file>) = <hex>` and ignores the PGP armor. The release is pinned in code; moving to a newer Fedora is a catalog edit.
- **`hatvert-core::images`**: cache and download. Cache directory `~/Library/Caches/hatvert/images/`. Download to `<name>.part`, verify SHA-256 against the CHECKSUM file fetched over HTTPS, then atomically rename. A file already in the cache whose size and checksum match is reused. Reports progress (bytes done / total).
- **`hatvert-core::backend::select`**: probes the host OS (`uname -s`, over the host's transport) and returns the Apple backend for Darwin, QEMU for Linux.
- **VM store** (`hatvert-core::store`): one directory per VM under `~/Library/Application Support/hatvert/vms/<vm-id>/` holding `vm.json` (the `VmSpec` plus boot media path), a sparse raw `disk.img`, the EFI variable store, the generated machine identifier, and a pidfile written by the helper.
- **`hatvert-vmhost`** (new crate, macOS only): `hatvert-vmhost --vm-dir <dir>`. Reads `vm.json`, builds a Virtualization.framework configuration (EFI boot loader, ISO as a read-only USB mass-storage device, disk as virtio block, virtio GPU, USB keyboard and pointing device, NAT network, entropy and balloon devices), opens a window with a VM view, and starts the VM. When the VM stops or the window closes, the process exits. Closing the window powers the VM off. Uses `objc2` bindings.
- **Service (`hatvertd`)**: creates jobs. `CreateVm` allocates the VM directory, ensures the image is cached (download job), creates the sparse disk, spawns `hatvert-vmhost` detached so it survives a service restart (under launchd this needs `AbandonProcessGroup` in the plist or an equivalent), and records the pid.
- **Protocol additions**: `ListImages` → catalog entries; `CreateVm { image_id, name, disk_gib, cpus, memory_mib }` → `Job { id }`; `GetJob { id }` → status `Downloading { done, total } | Verifying | Starting | Running { vm } | Failed { message }`. The GUI polls `GetJob` about once a second; this fits the existing one-request/one-response protocol, so no streaming is added.
- **Listing**: `ListVms` merges VMs from the store (state from pid liveness) with the discovered ones. Store VMs are not re-reported by discovery (match by the helper's `--vm-dir` argument).
- **GUI**: a **New VM** button opens a form: OS (a pick list with one item, preselected), name (default `fedora`), disk size in GiB (default 64), CPUs (default 4), memory in MiB (default 8192). **Create** switches to a progress view that polls the job, then returns to the list with the new VM shown as running; the VM's own window opens as a separate window.
- **CLI**: `hatvert vm create --image fedora-workstation --name NAME [--disk-gib N]` and `hatvert image list`, as thin clients. This lets the flow be tested without the GUI.
- **Signing and install**: `contrib/launchd/install.sh` also builds and installs `hatvert-vmhost` and ad-hoc signs it with an entitlements file (`contrib/macos/vmhost.entitlements`). `docs/mac.md` documents it. Development runs of an unsigned helper fail with a clear error message pointing at the signing step.

### Defaults chosen (proposals, not user-stated)

4 vCPU, 8192 MiB RAM, 64 GiB sparse disk, NAT networking, 1920x1200 virtual display, VM name `fedora`. The user is only asked about name and disk size plus the OS; CPUs and memory are prefilled and editable.

### Errors the user can hit

Download fails or is interrupted (partial file removed, job fails with the reason); checksum mismatch (file deleted, job fails); not enough disk space for the ISO (checked before downloading); name already in use; helper unsigned or Virtualization.framework unavailable (clear message); the service is not running (existing "Service unavailable" status).

### Testing

Unit tests for the catalog, the CHECKSUM-file parser, the cache decisions (hit, miss, corrupt, partial) against a local test file/server, the job state machine, and `vm.json` round-trips. The Virtualization.framework configuration can't be unit-tested without booting; acceptance is manual: **New VM → Fedora → Create → Fedora's installer boots in its own window**, and a second VM reuses the cached ISO without re-downloading.

### Decisions that settle the open edges

- **Spike first.** The first plan task proves, on this Mac, that a bare `hatvert-vmhost` binary spawned by the launchd agent can open a window, take focus and boot an EFI shell. A launchd *user* agent runs in the login session, so a window should work. If focus or menu-bar behaviour is wrong without a bundle, the fallback is wrapping the helper in a minimal `.app` bundle (Info.plist, same entitlement); the rest of the design is unchanged by that. Persistence past a service restart is proven in the same spike (`AbandonProcessGroup`).
- **Readiness.** The helper writes `status.json` in the VM directory (`starting`, `running`, or `failed` with a message) and the pid to `vm.pid`. The service watches the file and the child's exit. The job reaches `Running` only when the helper reports the VM started; an early exit (for example an unsigned binary) becomes `Failed { message }` carrying the helper's last status message.
- **Identity.** A store VM's `VmId` is its directory name, `<slug-of-name>-<6 hex chars>`, stable for life. Its state is `Running` while the pid is alive and `Stopped` otherwise. Stopped VMs stay listed; there is no start or stop control this round. Discovery does not recognise `hatvert-vmhost`, so no dedup between the two sources is needed.
- **Jobs** live in service memory only. After a service restart `GetJob` returns "unknown job" and the GUI shows that and returns to the list. A partial download restarts from scratch (resuming is the builder's option). VM directories with no helper pid and no `status.json` are left alone; cleanup is out of scope.
- **Finding the helper.** The service looks for `hatvert-vmhost` next to its own executable. `install.sh` installs both binaries into `~/.cargo/bin` and signs the helper. `hatvert-vmhost` builds to a stub that exits with an error on non-macOS so `crates/*` still builds on Linux.
- **Trait stays as is.** The `Hypervisor` trait is unchanged. The create flow, which is a long-running job, lives in the service and calls `backend::select` only to choose the macOS path or report "not supported on this host".
- **Disk space.** The ISO download is checked against free space before starting. The 64 GiB disk is sparse (`set_len` on APFS), so it is not checked against free space.
- **Names.** 1–40 characters, no path separators; unique among store VMs. The directory uses the id, so characters only matter for display.
- **Window close.** Closing the VM window while the VM runs shows a confirmation ("Power off this VM?") and powers off only on confirm.

## Left to the builder

Exact crate choices and versions for HTTP, SHA-256 and the objc2 bindings (subject to the publish-age policy); window sizing and title; precise error wording; whether progress uses a finer-grained poll than one second.

## Calls made without the user (please check)

- Release 45 pinned in the catalog rather than resolved at runtime.
- Closing the VM window powers the VM off, after a confirmation prompt.
- Spike-first plan for the helper window and survival across service restarts, with an `.app` bundle as the fallback.
- A `status.json` file is how the helper reports readiness and failure.
- Stopped VMs stay in the list but can't be restarted this round.
- Jobs are in-memory; a restarted service forgets them.
- The `Hypervisor` trait is left alone; the create flow lives in the service.
- SHA-256 from Fedora's CHECKSUM over HTTPS is the integrity check; GPG is out of scope.
- Job polling instead of streaming progress.
- Thin CLI commands added for headless testing.
- Defaults above (4 vCPU, 8 GiB, 64 GiB, 1920x1200, NAT, name `fedora`).
