#!/usr/bin/env bash
# Builds native/web (link checks and photo cleaning in Rust) into src/plugins/mephPrivacy/core.wasm.
# The result is in git, so building the client needs no Rust. Uses the rustup in ~/.cache/meph-rust.
set -euo pipefail
cd "$(dirname "$0")/../native/web"
R=~/.cache/meph-rust; export RUSTUP_HOME=$R/rustup CARGO_HOME=$R/cargo PATH=$R/cargo/bin:$PATH CARGO_TARGET_DIR=$R/target
# no paths from this computer in the file
export RUSTFLAGS="-Cpanic=immediate-abort -Zunstable-options --remap-path-prefix=$HOME=~"
cargo build --release --target wasm32-unknown-unknown -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size
install -m644 "$R/target/wasm32-unknown-unknown/release/meph_web.wasm" ../../src/plugins/mephPrivacy/core.wasm
python3 ../../tools/native-licenses.py ../../src/plugins/mephPrivacy/core.licenses.txt native/web
ls -l ../../src/plugins/mephPrivacy/core.wasm
