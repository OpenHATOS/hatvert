# hatvert

A cross-platform tool for managing VMs across multiple hosts and hypervisors.

**Status:** scaffold. The workspace builds the shape of the system; backend operations
(`create`, `start`, `stop`, …) are stubs that return `NotImplemented`.

## Layout

| Crate | Binary | Role |
|---|---|---|
| `hatvert-core` | (lib) | Models, `Transport` (local / SSH), `Hypervisor` backends, wire protocol, client |
| `hatvert-service` | `hatvertd` | Owns host and VM state; serves JSON lines on `127.0.0.1:7878` |
| `hatvert-cli` | `hatvert` | Command-line client for the service |
| `hatvert-gui` | `hatvert-gui` | [Iced](https://iced.rs) desktop client for the service |

## Design

Two independent axes, so every combination works without special cases:

- **Transport** — *where* commands run: `LocalTransport`, or `SshTransport` (shells out to the
  system `ssh`, so `~/.ssh/config`, agents and jump hosts keep working).
- **Hypervisor** — *what* manages the VM: `QemuBackend<T: Transport>` (local or over SSH), and
  `AppleVirtualizationBackend`.

Apple's Virtualization.framework can only be called from a process on the Mac that hosts the VM,
so remote Apple hosts are meant to run `hatvertd` themselves rather than be driven over plain SSH.

## Build

```sh
cargo build                  # everything, including the GUI (pulls in the Iced/wgpu stack)
cargo build -p hatvert-service -p hatvert-cli   # headless: no GUI or graphics libraries
cargo test
```

## Run the service automatically (macOS)

`contrib/launchd/install.sh` installs `hatvertd` as a launchd agent that starts at login. See
[docs/mac.md](docs/mac.md) for install, update and removal.

## Try it

```sh
cargo run -p hatvert-service          # terminal 1
cargo run -p hatvert-cli -- host list # terminal 2
cargo run -p hatvert-gui              # or the GUI
```
