#!/bin/sh
# Ad-hoc sign a hatvert-vmhost binary with the virtualization entitlement.
# Usage: contrib/macos/sign.sh <path-to-binary>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <binary>" >&2; exit 2; }
HERE="$(cd "$(dirname "$0")" && pwd)"
codesign --force --sign - --entitlements "$HERE/vmhost.entitlements" "$1"
