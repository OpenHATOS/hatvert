# Running hatvert on macOS

`hatvertd`, the hatvert service, can run as a per-user launchd agent so the CLI and GUI always have something to talk to. The agent starts at login and restarts if it exits.

Back to the [README](../README.md).

## Install

From the repo root:

```sh
contrib/launchd/install.sh
```

This builds `hatvertd` and the VM helper, installs both to `~/.cargo/bin`, signs the helper, writes `~/Library/LaunchAgents/com.hatvert.hatvertd.plist` and loads it. Check it with `hatvert ping`.

| What | Where |
|---|---|
| Binary | `~/.cargo/bin/hatvertd` |
| Agent definition | `~/Library/LaunchAgents/com.hatvert.hatvertd.plist` (template: `contrib/launchd/`) |
| Log | `~/Library/Logs/hatvertd.log` |

## Creating VMs

`hatvertd` creates VMs by starting one `hatvert-vmhost` helper per VM. The helper owns the VM and shows its window, so the VM keeps running if you close the GUI or restart the service. Closing a VM's window asks "Power off this VM?" first.

The installer puts `hatvert-vmhost` next to `hatvertd` in `~/.cargo/bin` and signs it. Virtualization.framework refuses to start a VM from a process without the `com.apple.security.virtualization` entitlement, so an unsigned helper fails with an error that mentions it. To sign a helper you built yourself:

```sh
contrib/macos/sign.sh path/to/hatvert-vmhost
```

| What | Where |
|---|---|
| Helper | `~/.cargo/bin/hatvert-vmhost` |
| Downloaded installer ISOs | `~/Library/Caches/hatvert/images/` (reused by later VMs) |
| VMs (disk, EFI variables, status) | `~/Library/Application Support/hatvert/vms/<vm-id>/` |

Uninstalling the agent leaves VMs and cached ISOs alone. Delete those folders yourself to reclaim the space.

## Update

The agent runs the installed binary, not `target/`, so a normal `cargo build` doesn't change what's running. After pulling or editing code, re-run the installer:

```sh
contrib/launchd/install.sh
```

It is safe to repeat. It stops the agent, rebuilds and reinstalls both binaries, re-signs the helper, rewrites the plist and loads the agent again. Expect a few seconds of downtime while the service restarts. VMs that are already running keep running.

## Remove

```sh
contrib/launchd/install.sh --uninstall
```

This stops the agent and deletes the plist. It leaves the binaries, the log, your VMs and the ISO cache in place. To clean up fully:

```sh
rm ~/.cargo/bin/hatvertd ~/.cargo/bin/hatvert-vmhost ~/Library/Logs/hatvertd.log
```

## Notes

- **Restarts take about 10 seconds.** If you kill the service, launchd waits for its default throttle interval before starting it again.
- **It only runs while you're logged in.** It's a user agent, not a system daemon, which suits discovering your own VMs. A headless Mac would need a LaunchDaemon instead.
- **Port.** The service listens on `127.0.0.1:7878`. The agent doesn't set `HATVERT_ADDR`, so it always uses that default.
