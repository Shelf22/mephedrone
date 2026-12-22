#!/usr/bin/env bash
# Builds the client in ~/.cache/meph-build, so the copy in dist/ (which the installed app uses) stays as it is.
#   tools/build-aside.sh [types]     types: also run the type check
set -euo pipefail
W=~/.cache/meph-build; cd "$(dirname "$0")/.."; mkdir -p "$W"
rsync -a --delete --exclude /node_modules --exclude /dist --exclude /app --exclude /shell --exclude /native --exclude /.vendor --exclude /.test --exclude /.git ./ "$W/"
ln -sfn "$PWD/node_modules" "$W/node_modules"
export EQUICORD_HASH="$(git rev-parse HEAD)"; cd "$W"
node --require=./scripts/suppressExperimentalWarnings.js scripts/build/build.mjs --disable-updater 2>&1 | tail -15 &
b=$!; if [ "${1:-}" = types ]; then node_modules/.bin/tsc --noEmit > tsc.log 2>&1 || true; grep -c 'error TS' tsc.log || true; grep 'error TS' tsc.log | grep -v 'communityplugins' | head -20 || true; fi
wait $b; ls -la dist/equibop
