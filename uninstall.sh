#!/usr/bin/env bash
# Puts Discord back to plain Vencord (or stock Discord if there was no Vencord). Your [MEPHEDRONE] settings stay in ~/.config/Mephedrone.
set -euo pipefail
done_any=0
for res in ~/.config/discord/app-*/resources; do
    [ -f "$res/app.asar" ] || continue
    # only touch a Discord that has our shim in it (older installs carried no mark, only the path of this folder)
    grep -qE 'MEPHEDRONE-SHIM|[Mm]ephedrone' "$res/app.asar" 2>/dev/null || grep -qF "$(cd "$(dirname "$0")" && pwd)" "$res/app.asar" 2>/dev/null || continue
    [ "$(stat -c%s "$res/app.asar")" -lt 4096 ] || continue
    done_any=1
    if [ -f "$res/app.asar.vencord-backup" ]; then
        mv -f "$res/app.asar.vencord-backup" "$res/app.asar"
        echo "restored Vencord in $res"
    elif [ -f "$res/_app.asar" ]; then
        mv -f "$res/_app.asar" "$res/app.asar"
        echo "restored stock Discord in $res"
    fi
done
rm -f ~/.local/share/applications/mephedrone-repair.desktop
if [ "$done_any" = 1 ]; then echo "Done. Restart Discord."; else echo "[MEPHEDRONE] isn't installed in any Discord here, nothing changed."; fi
