#!/usr/bin/env bash
# Makes the AppImage people download: native/package.sh → ~/.cache/meph-cef/out/
#
# Arch's Chromium (CEF) can play H.264, which Discord's GIFs and videos need; the official CEF downloads can't. But it
# wants Arch's libraries. So all of them come along, glibc and its loader too, and the start script runs the program
# with that loader. Then it doesn't matter how old the system is.
set -euo pipefail
cd "$(dirname "$0")"
C=~/.cache/meph-cef; D=$C/AppDir; OUT=$C/out; B=$D/app
TOOLS=$(ls -d ~/.cache/electron-builder/appimage@*/appimage-tools-runtime-*/ | tail -1)   # from `bun run package` in app/
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1); NAME=Mephedrone-$V-x86_64.AppImage
[ -z "$(git status --porcelain)" ] || echo "note: uncommitted changes go into this build" >&2
# no folder names from this computer in the program
export RUSTFLAGS="--remap-path-prefix=$HOME=~" CXXFLAGS="-ffile-prefix-map=$HOME=~" CFLAGS="-ffile-prefix-map=$HOME=~"
../tools/build-aside.sh > /dev/null; ./dev.sh release

rm -rf "$D"; mkdir -p "$B/lib" "$B/res/client" "$B/res/app" "$B/licenses" "$OUT"
RUN=$C/run
cp "$RUN"/*.so* "$RUN"/*.pak "$RUN"/*.dat "$RUN"/*.bin "$RUN"/*.json "$RUN/THIRD_PARTY_LICENSES.txt" "$B/"; cp -r "$RUN/locales" "$B/"
cp "$RUN/mephedrone" "$B/program"
cp "$RUN"/res/client/renderer.{js,css} "$RUN/res/client/renderer.js.LEGAL.txt" "$B/res/client/"
cp "$RUN"/res/app/renderer.{js,css} "$B/res/app/"; cp -rL "$RUN/res/static" "$B/res/"; rm -rf "$B/res/static/dist"
chmod -R u=rwX,go=rX "$B/res"

# every library the program and Chromium ask for, plus what NSS opens by itself
nss=$(ls /usr/lib/lib{softokn3,freebl3,freeblpriv3}.so)
{ ldd "$B/program" "$B/libcef.so" $nss | grep -oE '=> /[^ ]+' | cut -c4-; echo "$nss"; } |
    sort -u | grep -v "^$B\|^$RUN" | while read -r f; do cp -L "$f" "$B/lib/"; echo "$f"; done > "$C/libs.txt"
cp -L /usr/lib/ld-linux-x86-64.so.2 "$B/mephedrone"   # the loader, under the name people see in their task manager
xargs -a "$C/libs.txt" pacman -Qqo | sort -u | while read -r p; do
    pacman -Q "$p" >> "$B/licenses/versions.txt"; mkdir -p "$B/licenses/$p"; pacman -Qi "$p" | grep -E "^(Name|Version|URL|Licenses)" > "$B/licenses/$p/about.txt"
    [ ! -d "/usr/share/licenses/$p" ] || cp -rL "/usr/share/licenses/$p/." "$B/licenses/$p/"
done
cp -rL "$C"/raw/usr/share/licenses/* "$B/licenses/"; cp ../LICENSE "$D/"
cat > "$B/licenses/README.txt" <<S
[MEPHEDRONE] is GPL-3.0-or-later. Source: https://github.com/Shelf22/mephedrone (tag v$V)
The files in lib/ and libcef.so are unchanged from Arch Linux and CachyOS packages, versions in versions.txt.
Their sources and build recipes: https://gitlab.archlinux.org/archlinux/packaging/packages and https://github.com/CachyOS
S

cat > "$B/helper" <<'S'
#!/bin/sh
# Chromium's helper processes
exec "$MEPH_DIR/mephedrone" --library-path "$MEPH_DIR/lib:$MEPH_DIR" --argv0 mephedrone "$MEPH_DIR/program" "$@"
S
cat > "$D/AppRun" <<'S'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
export MEPH_DIR="$here/app" MEPH_LAUNCHER="${APPIMAGE:-$here/AppRun}"
# where Debian, Fedora and Arch keep the graphics driver's files; our copy of libgbm only knows Arch's place
export GBM_BACKENDS_PATH="${GBM_BACKENDS_PATH:-/usr/lib/x86_64-linux-gnu/gbm:/usr/lib64/gbm:/usr/lib/gbm}"
exec "$MEPH_DIR/helper" "$@"
S
chmod 755 "$B/helper" "$D/AppRun" "$B/mephedrone" "$B/program"
cat > "$D/mephedrone.desktop" <<S
[Desktop Entry]
Type=Application
Name=[MEPHEDRONE]
Comment=A private Discord client
Exec=AppRun %U
Icon=mephedrone
Categories=Network;InstantMessaging;
StartupWMClass=mephedrone
MimeType=x-scheme-handler/discord;
X-AppImage-Version=$V
S
cp ../app/static/icon.png "$D/mephedrone.png"; ln -s mephedrone.png "$D/.DirIcon"
if grep -rlaE "$HOME|$(git config --global user.email || echo no-email-set)" "$D"; then echo "^ these hold private paths or your email" >&2; exit 1; fi

rm -f "$C/fs" "$OUT/$NAME"
nice "$TOOLS/mksquashfs" "$D" "$C/fs" -root-owned -noappend -quiet -no-progress -comp zstd -Xcompression-level 19 -b 1M -processors 6
cat "$TOOLS/runtimes/runtime-x64" "$C/fs" > "$OUT/$NAME"; rm "$C/fs"; chmod 755 "$OUT/$NAME"
cd "$OUT"; sha256sum "$NAME" > SHA256SUMS.txt; ls -lh "$OUT"
