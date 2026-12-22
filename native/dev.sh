#!/usr/bin/env bash
# Builds the app and puts everything it needs into one folder that can be started from anywhere.
#   ./dev.sh [release]     result: ~/.cache/meph-cef/run/mephedrone
# MEPH_CLIENT: folder with the built client (renderer.js/.css); default is tools/build-aside.sh's output.
set -euo pipefail
cd "$(dirname "$0")"
C=~/.cache/meph-cef; RUN=$C/run
export CEF_PATH=$C/sdk CARGO_TARGET_DIR=$C/target CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
MEPH_HASH="$(git -C .. rev-parse --short HEAD)"; export MEPH_HASH
profile=debug; [ "${1:-}" = release ] && profile=release
nice cargo build $([ $profile = release ] && echo --release)
mkdir -p "$RUN/locales" "$RUN/res"
for f in libcef.so libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json icudtl.dat v8_context_snapshot.bin resources.pak chrome_100_percent.pak chrome_200_percent.pak; do [ -e "$RUN/$f" ] || ln "$C/sdk/$f" "$RUN/$f"; done
cp -lfn "$C"/sdk/locales/en-*.pak "$RUN/locales/"
install -m755 "$C/target/$profile/mephedrone" "$RUN/mephedrone"
ln -sfn "${MEPH_CLIENT:-$HOME/.cache/meph-build/dist/equibop}" "$RUN/res/client"
ln -sfn "${MEPH_APP:-$HOME/.cache/meph-build-app/dist/js}" "$RUN/res/app"
ln -sfn "$PWD/../app/static" "$RUN/res/static"
python3 ../tools/native-licenses.py "$RUN/THIRD_PARTY_LICENSES.txt" > /dev/null
