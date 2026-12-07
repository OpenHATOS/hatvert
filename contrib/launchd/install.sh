#!/bin/sh
# Install hatvertd as a per-user launchd agent (macOS). Safe to re-run: it
# rebuilds the binary and reloads the agent. Remove with: contrib/launchd/install.sh --uninstall
set -eu

LABEL=com.hatvert.hatvertd
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/hatvertd.log"
DOMAIN="gui/$(id -u)"

launchctl bootout "$DOMAIN/$LABEL" 2>/dev/null || true

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$PLIST"
    echo "removed $LABEL (binary left in ~/.cargo/bin; log at $LOG)"
    exit 0
fi

cargo install --locked --path "$ROOT/crates/hatvert-service" --force
BIN="$HOME/.cargo/bin/hatvertd"

mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs"
sed -e "s#__BIN__#$BIN#" -e "s#__LOG__#$LOG#" "$ROOT/contrib/launchd/$LABEL.plist" > "$PLIST"
plutil -lint "$PLIST" >/dev/null

launchctl bootstrap "$DOMAIN" "$PLIST"
echo "installed $LABEL -> $BIN (log: $LOG)"
