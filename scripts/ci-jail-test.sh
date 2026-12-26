#!/bin/sh
# FreeBSD CI Jail full-replacement integration test.
# Builds a lightweight ephemeral FreeBSD Jail from the host base system,
# replaces /bin/sh and all ROBUST applets with symlinks to `robust`,
# boots /etc/rc inside the Jail, verifies `sysrc` and `service`,
# and runs scripts/smoke-test.sh INSIDE the replaced Jail using rosh (/bin/sh).
#
# Requires root on FreeBSD (intended for GitHub Actions FreeBSD VM).
# Usage: sh scripts/ci-jail-test.sh [path/to/robust]

set -eu

ROBUST_BIN="${1:-./target/release/robust}"
if [ ! -x "$ROBUST_BIN" ]; then
    echo "ERROR: robust binary not found at $ROBUST_BIN" >&2
    exit 1
fi
ROBUST_BIN="$(realpath "$ROBUST_BIN")"
SMOKE_SCRIPT="$(realpath "$(dirname "$0")/smoke-test.sh")"

JAIL_NAME="robust_ci_$$"
JAIL_ROOT="/tmp/robust-ci-jail.$$"

cleanup() {
    set +e
    jail -r "$JAIL_NAME" 2>/dev/null
    umount "$JAIL_ROOT/dev" 2>/dev/null
    chflags -R noschg "$JAIL_ROOT" 2>/dev/null
    rm -rf "$JAIL_ROOT"
}
trap cleanup EXIT

echo "==> Creating ephemeral FreeBSD Jail root at $JAIL_ROOT"
mkdir -p "$JAIL_ROOT/dev" "$JAIL_ROOT/tmp" "$JAIL_ROOT/var/run" \
         "$JAIL_ROOT/var/tmp" "$JAIL_ROOT/var/log" "$JAIL_ROOT/var/db" \
         "$JAIL_ROOT/var/spool/lock" "$JAIL_ROOT/usr/local/bin" "$JAIL_ROOT/root"
chmod 1777 "$JAIL_ROOT/tmp" "$JAIL_ROOT/var/tmp"

# Copy minimal base directories needed for /etc/rc, service, sysrc, and runtime
for d in bin sbin lib libexec etc usr/bin usr/sbin usr/lib usr/libexec usr/share/misc usr/share/bsdconfig; do
    if [ -d "/$d" ]; then
        mkdir -p "$JAIL_ROOT/$d"
        cp -a "/$d/." "$JAIL_ROOT/$d/"
    fi
done

# Minimal rc.conf for fast, clean Jail boot
cat > "$JAIL_ROOT/etc/rc.conf" <<'EOF'
hostname="robust-ci-jail"
cron_enable="NO"
sendmail_enable="NONE"
syslogd_enable="NO"
clear_tmp_enable="YES"
EOF

# Install ROBUST binary into Jail and replace /bin/sh + all matching applets
cp "$ROBUST_BIN" "$JAIL_ROOT/usr/local/bin/robust"
chmod 0755 "$JAIL_ROOT/usr/local/bin/robust"

REPLACED=0
for applet in $("$ROBUST_BIN" --list); do
    for dir in bin sbin usr/bin usr/sbin; do
        target="$JAIL_ROOT/$dir/$applet"
        if [ -e "$target" ] || [ -L "$target" ]; then
            rm -f "$target"
            ln -s /usr/local/bin/robust "$target"
            REPLACED=$((REPLACED + 1))
        fi
    done
done

# Replace /bin/sh with ROBUST (rosh in POSIX sh mode)
rm -f "$JAIL_ROOT/bin/sh"
ln -s /usr/local/bin/robust "$JAIL_ROOT/bin/sh"
REPLACED=$((REPLACED + 1))

echo "==> Replaced $REPLACED binaries (including /bin/sh) with /usr/local/bin/robust"

# Mount devfs for the Jail
mount -t devfs devfs "$JAIL_ROOT/dev"

# Copy smoke-test script into the Jail (/root so /etc/rc.d/cleartmp does not purge it)
cp "$SMOKE_SCRIPT" "$JAIL_ROOT/root/smoke-test.sh"
chmod 0755 "$JAIL_ROOT/root/smoke-test.sh"

echo "==> Starting Jail '$JAIL_NAME'"
jail -c name="$JAIL_NAME" path="$JAIL_ROOT" host.hostname="robust-ci-jail" persist

echo "==> Verifying /bin/sh is ROBUST inside Jail"
jexec "$JAIL_NAME" /bin/sh -c 'echo "rosh/sh works: $((21 * 2))"'

echo "==> Running /etc/rc inside fully ROBUST-replaced Jail"
jexec "$JAIL_NAME" /bin/sh /etc/rc

echo "==> Testing sysrc and service inside Jail"
jexec "$JAIL_NAME" /usr/sbin/sysrc hostname
jexec "$JAIL_NAME" /usr/sbin/service -l >/dev/null
jexec "$JAIL_NAME" /usr/sbin/service cleanvar rcvar

echo "==> Running full smoke-test.sh INSIDE the replaced Jail (via ROBUST /bin/sh)"
jexec "$JAIL_NAME" /bin/sh /root/smoke-test.sh /usr/local/bin/robust

echo "==> FreeBSD Jail replacement integration test PASSED!"
