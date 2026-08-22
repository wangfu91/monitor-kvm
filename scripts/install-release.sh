#!/bin/sh

set -eu

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
project_dir=$(dirname -- "$script_dir")
target_dir=${CARGO_TARGET_DIR:-"$project_dir/target"}
source_binary="$target_dir/release/monitor-kvm"
install_dir=${MONITOR_KVM_INSTALL_DIR:-"${XDG_BIN_HOME:-$HOME/.local/bin}"}
installed_binary="$install_dir/monitor-kvm"

if [ ! -x "$source_binary" ]; then
    printf 'Release executable not found at %s\n' "$source_binary" >&2
    printf 'Build it first with: cargo build --release\n' >&2
    exit 1
fi

mkdir -p "$install_dir"

# Copy to a temporary file first so an existing command is replaced atomically.
temporary_binary="$install_dir/.monitor-kvm.tmp.$$"
trap 'rm -f "$temporary_binary"' EXIT HUP INT TERM
cp "$source_binary" "$temporary_binary"
chmod 755 "$temporary_binary"
mv -f "$temporary_binary" "$installed_binary"
trap - EXIT HUP INT TERM

printf 'Installed monitor-kvm to %s\n' "$installed_binary"

case ":$PATH:" in
    *":$install_dir:"*)
        printf 'Run it with: monitor-kvm --version\n'
        ;;
    *)
        printf '\n%s is not currently on PATH. Add this line to your shell profile:\n' "$install_dir"
        printf '  export PATH="%s:$PATH"\n' "$install_dir"
        ;;
esac
