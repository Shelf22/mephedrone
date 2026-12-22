#!/usr/bin/env bash
# Starts the Rust app next to the normal one: same settings and themes (copied once), but its own folder and its own login.
set -euo pipefail
new="${XDG_CONFIG_HOME:-$HOME/.config}/mephedrone-rust"; old="${XDG_CONFIG_HOME:-$HOME/.config}/mephedrone"
if [ ! -d "$new" ]; then
    mkdir -pm700 "$new"
    for f in settings.json settings themes userAssets; do [ -e "$old/$f" ] && cp -r "$old/$f" "$new/"; done
fi
export EQUICORD_USER_DATA_DIR="$new" MEPH_LAUNCHER="$(realpath "$0")"
exec "$HOME/.cache/meph-cef/run/mephedrone" "$@"
