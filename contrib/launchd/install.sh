#!/bin/sh
# Install hatvertd (and its VM helper, hatvert-vmhost) as a per-user launchd
# agent (macOS). Safe to re-run: it rebuilds both binaries, re-signs the helper
# and reloads the agent. Remove with: contrib/launchd/install.sh --uninstall
set -eu

LABEL=com.hatvert.hatvertd
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/hatvertd.log"
DOMAIN="gui/$(id -u)"

launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$PLIST"
    echo "removed $LABEL (binaries left in ~/.cargo/bin; log at $LOG; VMs and ISOs untouched)"
    exit 0
fi

cargo install --locked --path "$ROOT/crates/hatvert-service" --force
cargo install --locked --path "$ROOT/crates/hatvert-vmhost" --force
BIN="$HOME/.cargo/bin/hatvertd"
# The helper must carry the virtualization entitlement or it can't start a VM.
# (Reinstalling replaces the binary, so this runs every time.)
"$ROOT/contrib/macos/sign.sh" "$HOME/.cargo/bin/hatvert-vmhost"

mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
sed -e "s#__BIN__#$BIN#" -e "s#__LOG__#$LOG#" "$ROOT/contrib/launchd/$LABEL.plist" > "$PLIST"
plutil -lint "$PLIST" >/dev/null

launchctl bootstrap "$DOMAIN" "$PLIST"
echo "installed $LABEL -> $BIN (log: $LOG)"
