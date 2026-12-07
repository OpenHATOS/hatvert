# Running hatvert on macOS

`hatvertd`, the hatvert service, can run as a per-user launchd agent so the CLI and GUI always have something to talk to. The agent starts at login and restarts if it exits.

Back to the [README](../README.md).

## Install

From the repo root:

```sh
contrib/launchd/install.sh
```

This builds `hatvertd`, installs it to `~/.cargo/bin/hatvertd`, writes `~/Library/LaunchAgents/com.hatvert.hatvertd.plist` and loads it. Check it with `hatvert ping`.

| What | Where |
|---|---|
| Binary | `~/.cargo/bin/hatvertd` |
| Agent definition | `~/Library/LaunchAgents/com.hatvert.hatvertd.plist` (template: `contrib/launchd/`) |
| Log | `~/Library/Logs/hatvertd.log` |

## Update

The agent runs the installed binary, not `target/`, so a normal `cargo build` doesn't change what's running. After pulling or editing code, re-run the installer:

```sh
contrib/launchd/install.sh
```

It is safe to repeat. It stops the agent, rebuilds and reinstalls the binary, rewrites the plist and loads the agent again. Expect a few seconds of downtime while the service restarts.

## Remove

```sh
contrib/launchd/install.sh --uninstall
```

This stops the agent and deletes the plist. It leaves `~/.cargo/bin/hatvertd` and `~/Library/Logs/hatvertd.log` in place. To clean up fully:

```sh
rm ~/.cargo/bin/hatvertd ~/Library/Logs/hatvertd.log
```

## Notes

- **Restarts take about 10 seconds.** If you kill the service, launchd waits for its default throttle interval before starting it again.
- **It only runs while you're logged in.** It's a user agent, not a system daemon, which suits discovering your own VMs. A headless Mac would need a LaunchDaemon instead.
- **Port.** The service listens on `127.0.0.1:7878`. The agent doesn't set `HATVERT_ADDR`, so it always uses that default.
