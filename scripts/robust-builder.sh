#!/bin/sh
# ROBUST Build, Custom-Profile, Bundle & Distribution Utility (CLI + bsddialog TUI)
#
# Usage:
#   scripts/robust-builder.sh                              # Launch interactive TUI
#   scripts/robust-builder.sh --tui                        # Launch interactive TUI
#   scripts/robust-builder.sh profile <name> [-o <out>] [--debug]
#   scripts/robust-builder.sh custom <f1,f2,...> -o <out> [--debug]
#   scripts/robust-builder.sh bundle <script.sh> -o <out> [--features <f1,...> | --auto] [--debug]
#   scripts/robust-builder.sh dist [-o <dir>] [--debug]
#   scripts/robust-builder.sh --help

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
CLI_CARGO="$REPO_ROOT/crates/robust-cli/Cargo.toml"

# Locate bsddialog (prefer ROBUST's own bsddialog, fallback to system bsddialog)
find_dialog() {
    if [ -x "$REPO_ROOT/target/release/robust" ]; then
        DIALOG_CMD="$REPO_ROOT/target/release/robust bsddialog"
    elif [ -x "$REPO_ROOT/target/debug/robust" ]; then
        DIALOG_CMD="$REPO_ROOT/target/debug/robust bsddialog"
    elif command -v bsddialog >/dev/null 2>&1; then
        DIALOG_CMD="bsddialog"
    elif command -v dialog >/dev/null 2>&1; then
        DIALOG_CMD="dialog"
    else
        echo "error: bsddialog not found. Build robust first: cargo build -p robust-cli" >&2
        exit 1
    fi
}

# List all individual crate features defined in crates/robust-cli/Cargo.toml
list_all_features() {
    awk '
        /^\[features\]/ { in_feat=1; next }
        /^\[/ { in_feat=0 }
        in_feat && /^[a-z0-9"_"-]+ = \["dep:cmd-/ {
            name=$1
            gsub(/"/, "", name)
            print name
        }
    ' "$CLI_CARGO" | sort
}

# Auto-detect ROBUST features referenced in a shell script (always includes rosh)
detect_script_features() {
    script="$1"
    feats="rosh"
    all_feats=$(list_all_features)
    for f in $all_feats; do
        [ "$f" = "rosh" ] && continue
        # Check for whole-word occurrence of feature name (or common aliases)
        pat="$f"
        case "$f" in
            bsddialog) pat="bsddialog|dialog" ;;
            bintrans)  pat="bintrans|base64|b64encode|b64decode|uuencode|uudecode" ;;
            md5)       pat="md5|md5sum|sha1|sha1sum|sha256|sha256sum|sha512|sha512sum" ;;
            gzip)      pat="gzip|gunzip|zcat" ;;
            bzip2)     pat="bzip2|bunzip2|bzcat" ;;
            xz)        pat="xz|unxz|xzcat" ;;
            zstd)      pat="zstd|unzstd|zstdcat" ;;
            test)      pat="test|\\[" ;;
            pkill)     pat="pkill|pgrep" ;;
            chown)     pat="chown|chgrp" ;;
            id)        pat="id|whoami|groups" ;;
            stat)      pat="stat|readlink" ;;
            less)      pat="less|more" ;;
            hexdump)   pat="hexdump|hd|od" ;;
            xinstall)  pat="install" ;;
        esac
        if grep -Eq "(^|[^A-Za-z0-9_-])($pat)([^A-Za-z0-9_-]|$)" "$script"; then
            feats="$feats,$f"
        fi
    done
    printf '%s\n' "$feats"
}

get_version() {
    awk -F'"' '/^version = / { print $2; exit }' "$CLI_CARGO"
}

build_binary() {
    mode="$1"        # release | debug
    features="$2"    # "default" or comma-separated feature list
    out_path="$3"
    embed_script="${4:-}"

    if [ "$mode" = "debug" ]; then
        cargo_profile=""
        built_bin="$REPO_ROOT/target/debug/robust"
    else
        cargo_profile="--release"
        built_bin="$REPO_ROOT/target/release/robust"
    fi

    echo "==> Building ROBUST ($mode, features=$features)..."
    if [ -n "$embed_script" ]; then
        echo "    embedding script: $embed_script"
    fi

    if [ "$features" = "default" ]; then
        (
            cd "$REPO_ROOT"
            ROBUST_EMBED_SCRIPT="$embed_script" \
                cargo build $cargo_profile -p robust-cli
        )
    else
        (
            cd "$REPO_ROOT"
            ROBUST_EMBED_SCRIPT="$embed_script" \
                cargo build $cargo_profile -p robust-cli --no-default-features --features "$features"
        )
    fi

    if [ -n "$out_path" ]; then
        _bin_dir=$(dirname -- "$out_path")
        mkdir -p "$_bin_dir"
        cp "$built_bin" "$out_path"
        chmod 755 "$out_path"
        _bin_size=$(ls -lh "$out_path" | awk '{print $5}')
        echo "==> Created: $out_path ($_bin_size)"
    fi
}

cmd_profile() {
    prof="${1:-}"
    shift || true
    out_path=""
    mode="release"
    while [ $# -gt 0 ]; do
        case "$1" in
            -o|--output) out_path="$2"; shift 2 ;;
            --debug) mode="debug"; shift ;;
            *) echo "error: unknown option: $1" >&2; exit 1 ;;
        esac
    done

    case "$prof" in
        full)        feats="default"; default_out="$REPO_ROOT/dist/robust" ;;
        core)        feats="profile-core"; default_out="$REPO_ROOT/dist/robust-core" ;;
        text)        feats="profile-text"; default_out="$REPO_ROOT/dist/robust-text" ;;
        file)        feats="profile-file"; default_out="$REPO_ROOT/dist/robust-file" ;;
        archive)     feats="profile-archive"; default_out="$REPO_ROOT/dist/robust-archive" ;;
        process)     feats="profile-process"; default_out="$REPO_ROOT/dist/robust-process" ;;
        hash-encode) feats="profile-hash-encode"; default_out="$REPO_ROOT/dist/robust-hash-encode" ;;
        tui)         feats="profile-tui"; default_out="$REPO_ROOT/dist/robust-tui" ;;
        *)
            echo "error: unknown profile '$prof' (valid: full, core, text, file, archive, process, hash-encode, tui)" >&2
            exit 1
            ;;
    esac

    [ -z "$out_path" ] && out_path="$default_out"
    build_binary "$mode" "$feats" "$out_path" ""
}

cmd_custom() {
    feats="${1:-}"
    shift || true
    out_path="$REPO_ROOT/dist/robust-custom"
    mode="release"
    while [ $# -gt 0 ]; do
        case "$1" in
            -o|--output) out_path="$2"; shift 2 ;;
            --debug) mode="debug"; shift ;;
            *) echo "error: unknown option: $1" >&2; exit 1 ;;
        esac
    done
    if [ -z "$feats" ]; then
        echo "error: feature list required (e.g. rosh,ls,cat,grep)" >&2
        exit 1
    fi
    build_binary "$mode" "$feats" "$out_path" ""
}

cmd_bundle() {
    script="${1:-}"
    shift || true
    out_path=""
    feats=""
    auto=0
    mode="release"
    while [ $# -gt 0 ]; do
        case "$1" in
            -o|--output) out_path="$2"; shift 2 ;;
            --features) feats="$2"; shift 2 ;;
            --auto) auto=1; shift ;;
            --debug) mode="debug"; shift ;;
            *) echo "error: unknown option: $1" >&2; exit 1 ;;
        esac
    done

    if [ -z "$script" ] || [ ! -f "$script" ]; then
        echo "error: script file not found: $script" >&2
        exit 1
    fi
    if [ -z "$out_path" ]; then
        base=$(basename -- "$script" .sh)
        out_path="$REPO_ROOT/dist/$base"
    fi

    # Resolve absolute path for ROBUST_EMBED_SCRIPT
    script_abs=$(CDPATH= cd -- "$(dirname -- "$script")" && pwd)/$(basename -- "$script")

    if [ "$auto" -eq 1 ] || [ -z "$feats" ]; then
        feats=$(detect_script_features "$script_abs")
        echo "==> Auto-detected features: $feats"
    else
        case ",$feats," in
            *,rosh,*) ;;
            *) feats="rosh,$feats" ;;
        esac
    fi

    build_binary "$mode" "$feats" "$out_path" "$script_abs"
    echo "==> Bundle ready! Inspect anytime with: $out_path --robust-inspect"
}

cmd_dist() {
    dist_dir="$REPO_ROOT/dist"
    mode="release"
    while [ $# -gt 0 ]; do
        case "$1" in
            -o|--output) dist_dir="$2"; shift 2 ;;
            --debug) mode="debug"; shift ;;
            *) echo "error: unknown option: $1" >&2; exit 1 ;;
        esac
    done

    mkdir -p "$dist_dir"
    dist_dir=$(CDPATH= cd -- "$dist_dir" && pwd)

    ver=$(get_version)
    arch=$(uname -m)
    os=$(uname -s | tr '[:upper:]' '[:lower:]')
    pkg_name="robust-${ver}-${arch}-${os}"
    stage="$dist_dir/$pkg_name"

    rm -rf "$stage"
    mkdir -p "$stage"

    # 1. Build full ROBUST binary
    build_binary "$mode" "default" "$stage/robust" ""

    # Use compiled target triple from robust --info when available (accurate under Linuxulator too)
    target_triple=$("$stage/robust" --info | awk '/target:/ { print $2; exit }')
    if [ -n "$target_triple" ] && [ "robust-${ver}-${target_triple}" != "$pkg_name" ]; then
        new_pkg="robust-${ver}-${target_triple}"
        rm -rf "$dist_dir/$new_pkg"
        mv "$stage" "$dist_dir/$new_pkg"
        pkg_name="$new_pkg"
        stage="$dist_dir/$pkg_name"
    fi

    # 2. Build standalone TUI installer using compile-time script embedding (Step 2!)
    installer_feats="rosh,bsddialog,cp,mkdir,ln,rm,ls,chmod,id,uname,echo,test,cat,dirname,basename,realpath"
    build_binary "$mode" "$installer_feats" "$stage/robust-setup" "$REPO_ROOT/scripts/robust-installer.sh"

    # 3. Copy docs/license
    [ -f "$REPO_ROOT/README.md" ] && cp "$REPO_ROOT/README.md" "$stage/"
    [ -f "$REPO_ROOT/README.ja.md" ] && cp "$REPO_ROOT/README.ja.md" "$stage/"
    [ -f "$REPO_ROOT/LICENSE" ] && cp "$REPO_ROOT/LICENSE" "$stage/"

    # 4. Create distribution archives using ROBUST's own tar + sha256sum!
    echo "==> Packaging $pkg_name archives..."
    (
        cd "$dist_dir"
        "$stage/robust" tar -czf "${pkg_name}.tar.gz" "$pkg_name"
        "$stage/robust" tar --zstd -cf "${pkg_name}.tar.zst" "$pkg_name"
        "$stage/robust" sha256sum "${pkg_name}.tar.gz" "${pkg_name}.tar.zst" > "${pkg_name}.SHA256SUMS"
    )

    echo "==> Distribution artifacts created in $dist_dir:"
    ls -lh "$dist_dir/${pkg_name}.tar.gz" "$dist_dir/${pkg_name}.tar.zst" "$dist_dir/${pkg_name}.SHA256SUMS"
}

run_tui() {
    find_dialog
    while true; do
        choice=$($DIALOG_CMD --stdout --title "ROBUST Builder" \
            --backtitle "ROBUST $(get_version) — Custom Build, Bundle & Dist Utility" \
            --menu "Select an action:" 0 0 6 \
            "full"     "Build full ROBUST binary (all applets)" \
            "profiles" "Build genre-based binaries (core/text/file/archive/tui...)" \
            "custom"   "Pick individual applets with checklist" \
            "bundle"   "Bundle a shell script into a single standalone binary" \
            "dist"     "Build ROBUST distribution archive + TUI installer" \
            "quit"     "Exit" 2>/dev/null) || break

        case "$choice" in
            quit|"") break ;;
            full)
                out=$($DIALOG_CMD --stdout --title "Full Build" \
                    --inputbox "Output binary path:" 0 56 "$REPO_ROOT/dist/robust") || continue
                build_binary "release" "default" "$out" ""
                $DIALOG_CMD --title "Done" --msgbox "Built full ROBUST binary:\n$out" 0 0 || true
                ;;
            profiles)
                selected=$($DIALOG_CMD --stdout --title "Genre Profiles" \
                    --checklist "Select genre binaries to build (Space to toggle):" 0 0 7 \
                    "core"        "Minimal core shell & file/proc utils" on \
                    "text"        "Text processing (awk, sed, grep, diff, sort...)" off \
                    "file"        "File & disk utilities (ls, cp, find, stat, df...)" off \
                    "archive"     "Archive & compression (tar, gzip, xz, zstd...)" off \
                    "process"     "Process & system utilities (ps, pkill, env...)" off \
                    "hash-encode" "Hash & encoding (sha256, base64, hexdump...)" off \
                    "tui"         "TUI suite (rosh, bsddialog, rustee, less)" off) || continue
                [ -z "$selected" ] && continue
                for p in $selected; do
                    cmd_profile "$p"
                done
                $DIALOG_CMD --title "Done" --msgbox "Built selected genre binaries in:\n$REPO_ROOT/dist/" 0 0 || true
                ;;
            custom)
                # Build checklist arguments dynamically
                set --
                for f in $(list_all_features); do
                    state="off"
                    case "$f" in
                        rosh|ls|cat|cp|mv|rm|echo) state="on" ;;
                    esac
                    set -- "$@" "$f" "cmd-$f" "$state"
                done
                picked=$($DIALOG_CMD --stdout --title "Custom Applet Selection" \
                    --checklist "Select crates to include (Space to toggle):" 22 60 14 "$@") || continue
                [ -z "$picked" ] && continue
                feats=$(printf '%s\n' $picked | paste -sd, -)
                out=$($DIALOG_CMD --stdout --title "Custom Build Output" \
                    --inputbox "Output binary path:" 0 56 "$REPO_ROOT/dist/robust-custom") || continue
                build_binary "release" "$feats" "$out" ""
                $DIALOG_CMD --title "Done" --msgbox "Built custom ROBUST binary:\n$out\n\nFeatures: $feats" 0 0 || true
                ;;
            bundle)
                script=$($DIALOG_CMD --stdout --title "Script Bundle" \
                    --inputbox "Shell script path to embed:" 0 60 "$REPO_ROOT/examples/hello-tui.sh") || continue
                if [ ! -f "$script" ]; then
                    $DIALOG_CMD --title "Error" --msgbox "File not found:\n$script" 0 0 || true
                    continue
                fi
                auto_feats=$(detect_script_features "$script")
                feats=$($DIALOG_CMD --stdout --title "Bundle Features" \
                    --inputbox "Included features (auto-detected, edit if needed):" 0 64 "$auto_feats") || continue
                base=$(basename -- "$script" .sh)
                out=$($DIALOG_CMD --stdout --title "Bundle Output" \
                    --inputbox "Output standalone binary path:" 0 60 "$REPO_ROOT/dist/$base") || continue
                cmd_bundle "$script" -o "$out" --features "$feats"
                $DIALOG_CMD --title "Done" --msgbox "Standalone binary created:\n$out\n\nInspect with: $out --robust-inspect" 0 0 || true
                ;;
            dist)
                out_dir=$($DIALOG_CMD --stdout --title "Distribution Package" \
                    --inputbox "Output directory:" 0 56 "$REPO_ROOT/dist") || continue
                cmd_dist -o "$out_dir"
                $DIALOG_CMD --title "Done" --msgbox "Distribution package created in:\n$out_dir" 0 0 || true
                ;;
        esac
    done
}

print_usage() {
    cat <<'EOF'
ROBUST Build, Custom-Profile, Bundle & Distribution Utility

Usage:
  scripts/robust-builder.sh                              Launch interactive bsddialog TUI
  scripts/robust-builder.sh --tui                        Launch interactive bsddialog TUI
  scripts/robust-builder.sh profile <name> [-o <out>] [--debug]
      Build a genre profile binary:
        full | core | text | file | archive | process | hash-encode | tui
  scripts/robust-builder.sh custom <f1,f2,...> -o <out> [--debug]
      Build a custom binary containing only the specified crate features
  scripts/robust-builder.sh bundle <script.sh> -o <out> [--features <f1,...> | --auto] [--debug]
      Embed a shell script at compile time into a standalone executable binary
  scripts/robust-builder.sh dist [-o <dir>] [--debug]
      Build ROBUST distribution archives (.tar.gz, .tar.zst, SHA256SUMS) + TUI installer
EOF
}

case "${1:-}" in
    ""|--tui) run_tui ;;
    -h|--help) print_usage ;;
    profile) shift; cmd_profile "$@" ;;
    custom)  shift; cmd_custom "$@" ;;
    bundle)  shift; cmd_bundle "$@" ;;
    dist)    shift; cmd_dist "$@" ;;
    *)
        echo "error: unknown subcommand: $1" >&2
        print_usage >&2
        exit 1
        ;;
esac
