#!/bin/sh
# Clone an iocage Jail and replace all ROBUST-implemented base commands (+ /bin/sh)
# inside the cloned Jail with symlinks to /usr/local/bin/robust for full rc/boot testing.
#
# Usage:
#   sudo scripts/test-jail-replace.sh <source-jail> <test-jail> [robust-binary]
#
# Example:
#   cargo build --release -p robust-cli
#   sudo scripts/test-jail-replace.sh jwork0 jtest_rosh

set -eu

usage() {
    echo "usage: $0 <source-jail> <test-jail> [robust-binary]" >&2
    exit 1
}

[ $# -ge 2 ] && [ $# -le 3 ] || usage

SRC_JAIL="$1"
DST_JAIL="$2"
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_DIR=$(dirname -- "$SCRIPT_DIR")
ROBUST_BIN="${3:-$REPO_DIR/target/release/robust}"

if [ "$(id -u)" -ne 0 ]; then
    echo "error: this script must be run as root (for iocage clone and rootfs edits)." >&2
    exit 1
fi

if [ "$SRC_JAIL" = "$DST_JAIL" ]; then
    echo "error: <source-jail> and <test-jail> must be different." >&2
    exit 1
fi

if [ ! -x "$ROBUST_BIN" ]; then
    echo "error: robust binary not found or not executable: $ROBUST_BIN" >&2
    echo "hint: run 'cargo build --release -p robust-cli' first, or pass the binary path as arg 3." >&2
    exit 1
fi

find_jail_root() {
    zfs list -H -o mountpoint 2>/dev/null | awk -v j="$1" '
        $0 ~ ("/iocage/jails/" j "/root$") { print; exit }
    '
}

if [ -n "$(find_jail_root "$DST_JAIL")" ]; then
    echo "error: destination jail '$DST_JAIL' already exists." >&2
    echo "hint: remove it first with 'sudo iocage stop $DST_JAIL; sudo iocage destroy -f $DST_JAIL'" >&2
    exit 1
fi

echo "==> Cloning iocage jail '$SRC_JAIL' -> '$DST_JAIL' ..."
iocage clone "$SRC_JAIL" -n "$DST_JAIL"

ROOT=$(find_jail_root "$DST_JAIL")

if [ -z "$ROOT" ] || [ ! -d "$ROOT/bin" ] || [ ! -e "$ROOT/bin/sh" ]; then
    echo "error: invalid jail rootfs: $ROOT" >&2
    exit 1
fi

echo "==> Installing robust binary to $ROOT/usr/local/bin/robust ..."
mkdir -p "$ROOT/usr/local/bin"
cp -f "$ROBUST_BIN" "$ROOT/usr/local/bin/robust"
chmod 0755 "$ROOT/usr/local/bin/robust"

# Also link original ROBUST applets (e.g. rosh) into /usr/local/bin
ln -sf /usr/local/bin/robust "$ROOT/usr/local/bin/rosh"

BACKUP_DIR="$ROOT/root/robust-orig-backup"
mkdir -p "$BACKUP_DIR"

# Collect all ROBUST applets + sh (POSIX mode via rosh)
APPLETS=$("$ROBUST_BIN" --list)
APPLETS="$APPLETS
sh"

REPLACED=0
for dir in bin sbin usr/bin usr/sbin; do
    [ -d "$ROOT/$dir" ] || continue
    for cmd in $APPLETS; do
        target="$ROOT/$dir/$cmd"
        if [ -e "$target" ] || [ -L "$target" ]; then
            mkdir -p "$BACKUP_DIR/$dir"
            chflags noschg "$target" 2>/dev/null || true
            mv "$target" "$BACKUP_DIR/$dir/$cmd"
            ln -s /usr/local/bin/robust "$target"
            REPLACED=$((REPLACED + 1))
        fi
    done
done

echo ""
echo "==> Done! Replaced $REPLACED command paths in '$DST_JAIL' ($ROOT)."
echo "    Originals backed up to: $BACKUP_DIR"
echo ""
echo "Next steps:"
echo "  iocage start $DST_JAIL"
echo "  iocage console $DST_JAIL"
echo ""
echo "Debug if /etc/rc stalls:"
echo "  jexec $DST_JAIL ps aux"
echo "  jexec $DST_JAIL /bin/sh -x /etc/rc"
echo ""
echo "Cleanup when finished:"
echo "  iocage stop $DST_JAIL"
echo "  iocage destroy -f $DST_JAIL"
