#!/usr/bin/env bash
# Builds the Phoenix plugin and runs its tests in Sunbird's stand-in for Discord. No Discord, account or network.
#   native/phoenix/test.sh [test name]      plugin: ~/.cache/meph-sunbird/out/plugins/mephedrone-privacy.wasm
# Needs once: a rustup in ~/.cache/meph-rust, so the system's own Rust stays as it is.
set -euo pipefail
cd "$(dirname "$0")"
C=~/.cache/meph-sunbird; S=$C/src; OUT=$C/out; R=~/.cache/meph-rust
REV=$(sed -n 's/.*rev = "\([0-9a-f]*\)".*/\1/p' Cargo.toml)
[ -d "$S" ] || git clone -q https://github.com/sunbird-tools/sunbird "$S"
[ "$(git -C "$S" rev-parse HEAD)" = "$REV" ] || { git -C "$S" fetch -q origin "$REV"; git -C "$S" checkout -q "$REV"; }
T=$S/crates/plugin-harness/tests/plugins
cp tests/mephedrone_privacy.rs "$T/"
grep -q "^mod mephedrone_privacy" "$T/main.rs" || echo "mod mephedrone_privacy;" >> "$T/main.rs"
mkdir -p "$OUT/events" "$OUT/plugins"
# the stand-in only has to know the names of the events
grep -oE '"[A-Z][A-Z0-9_]+"' "$S/crates/sdk/src/lib.rs" | tr -d '"' | sort -u > "$OUT/events/linux.events"
# without binaryen the plugin only gets a bit bigger
if ! command -v wasm-opt > /dev/null; then
    printf '#!/bin/sh\nwhile [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift;; -*) ;; *) in=$1;; esac; shift; done\ncp "$in" "$out"\n' > "$C/wasm-opt"
    chmod +x "$C/wasm-opt"; export WASM_OPT=$C/wasm-opt
fi
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-5}"
(cd "$S" && CARGO_TARGET_DIR=$C/target nice cargo build -q --release -p stand-in -p plugin-pack)
RUSTUP_HOME=$R/rustup CARGO_HOME=$R/cargo PATH=$R/cargo/bin:$PATH CARGO_TARGET_DIR=$R/target \
    nice "$C/target/release/plugin-pack" "$PWD/mephedrone-privacy" --out "$OUT/plugins"
cd "$S"
SUNBIRD_STAND_IN=$C/target/release/libstand_in.so SUNBIRD_EVENTS=$OUT/events SUNBIRD_PLUGINS=$OUT/plugins \
    CARGO_TARGET_DIR=$C/target nice cargo test -q -p plugin-harness --test plugins -- "mephedrone_privacy::${1:-}"
