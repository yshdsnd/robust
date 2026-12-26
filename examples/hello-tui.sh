#!/bin/sh
# Example standalone TUI application bundled with ROBUST (rosh + bsddialog).
# Build:
#   scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

set -eu

NAME=$(bsddialog --stdout --title "ROBUST Standalone TUI Demo" \
    --backtitle "Single-Binary TUI App (rosh + bsddialog)" \
    --inputbox "What is your name?" 0 46 "${USER:-Yoshi}") || exit 0

HOST=$(hostname)
OS=$(uname -sr)

bsddialog --title "Hello, $NAME!" \
    --backtitle "Single-Binary TUI App (rosh + bsddialog)" \
    --msgbox "Welcome to ROBUST!\n\nHost: $HOST\nOS:   $OS\nArgs: $*" 0 0
