#!/bin/sh
# ROBUST Distribution TUI Installer
# Intended to be embedded into `robust-setup` via ROBUST_EMBED_SCRIPT.

set -eu

SELF_DIR=$(dirname -- "$(realpath "$0")")
ROBUST_BIN="$SELF_DIR/robust"

if [ ! -x "$ROBUST_BIN" ]; then
    bsddialog --title "ROBUST Installer" \
        --msgbox "Error: 'robust' binary not found next to this installer:\n$ROBUST_BIN" 0 0
    exit 1
fi

VER=$("$ROBUST_BIN" --version)

bsddialog --title "ROBUST Installer" \
    --backtitle "ROBUST Distribution Setup ($VER)" \
    --yesno "Welcome to the ROBUST Installer!\n\nDetected binary:\n  $VER\n\nProceed with installation?" 0 0 || exit 0

DEFAULT_DIR="/usr/local/bin"
if [ "$(id -u)" -ne 0 ]; then
    DEFAULT_DIR="${HOME:-/tmp}/.local/bin"
fi

TARGET_DIR=$(bsddialog --stdout --title "Install Directory" \
    --backtitle "ROBUST Distribution Setup ($VER)" \
    --inputbox "Enter destination directory:" 0 56 "$DEFAULT_DIR") || exit 0

[ -z "$TARGET_DIR" ] && exit 0

MODE=$(bsddialog --stdout --title "Installation Mode" \
    --backtitle "ROBUST Distribution Setup ($VER)" \
    --menu "How would you like to install ROBUST into $TARGET_DIR?" 0 0 3 \
    "binary"   "Install 'robust' binary only (no applet symlinks)" \
    "symlinks" "Install 'robust' + all applet symlinks (force overwrite)" \
    "safe"     "Install 'robust' + symlinks (skip existing commands)") || exit 0

mkdir -p "$TARGET_DIR"

case "$MODE" in
    binary)
        cp "$ROBUST_BIN" "$TARGET_DIR/robust"
        chmod 755 "$TARGET_DIR/robust"
        SUMMARY="Installed $TARGET_DIR/robust (binary only)."
        ;;
    symlinks)
        "$ROBUST_BIN" --install --copy --force "$TARGET_DIR"
        SUMMARY="Installed robust and all applet symlinks into:\n$TARGET_DIR"
        ;;
    safe)
        "$ROBUST_BIN" --install --copy "$TARGET_DIR" || true
        SUMMARY="Installed robust and non-conflicting symlinks into:\n$TARGET_DIR"
        ;;
esac

bsddialog --title "Installation Complete" \
    --backtitle "ROBUST Distribution Setup ($VER)" \
    --msgbox "$SUMMARY\n\nVerify with:\n  $TARGET_DIR/robust --info" 0 0
