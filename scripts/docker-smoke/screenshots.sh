#!/usr/bin/env bash
# Usage (inside the supa-dev-smoke image): screenshots.sh <binary> <out_dir> <label>
# Writes <label>-{fresh,configured,home,settings}-<w>x<h>.png at MIN_WxMIN_H (default 940x680) and 1600x1000.
# Xvfb has no window manager, so min-size hints are not enforced: pass the build's minimum via MIN_W/MIN_H.
# SETTINGS_XY is the window-relative click on the sidebar «Настройка» item (v0.1.3 layout); empty skips it.
set -euo pipefail
bin=$(realpath "$1") out=$2 label=$3
settings_xy=${SETTINGS_XY-60 183}
export DISPLAY=:99
mkdir -p "$out"
xdpyinfo >/dev/null 2>&1 || { Xvfb :99 -screen 0 1920x1200x24 >/tmp/xvfb.log 2>&1 & sleep 2; }

work=$(mktemp -d)
mkdir -p "$work/fresh" "$work/configured" "$HOME/workspace"
echo '{"workspace": "/home/tester/workspace", "cloud_model": "qwen4-max", "gateway_port": 1236, "setup_completed": true, "yolo": true}' >"$work/configured/config.json"
(umask 077 && echo '{"qwen":"synthetic-key"}' >"$work/configured/secrets.bin")
# «home»: configured + managed Python + stub Qwen Code / lms, so the main screen shows status and sessions.
cp -a "$work/configured" "$work/home"
SUPA_DEV_HOME="$work/home" "$bin" --bootstrap >/dev/null 2>&1
mkdir -p "$HOME/.local/lib/qwen-code/node/bin" "$HOME/.local/lib/qwen-code/lib" "$HOME/.lmstudio/bin"
touch "$HOME/.local/lib/qwen-code/lib/cli.js"
cat >"$HOME/.local/lib/qwen-code/node/bin/node" <<'STUB'
#!/bin/sh
case "$*" in *"sessions list"*)
  for i in 1 2 3 4 5 6 7; do
    printf '{"sessionId":"0000000%s-demo-session","mtime":%s000,"prompt":"Сессия %s: рефакторинг сцены и проверка ссылок на ассеты","cwd":"%s"}\n' "$i" "$((1796660000 - i * 3600))" "$i" "$PWD"
  done;;
esac
STUB
cat >"$HOME/.lmstudio/bin/lms" <<'STUB'
#!/bin/sh
echo '{"status":"not-running"}'
STUB
chmod +x "$HOME/.local/lib/qwen-code/node/bin/node" "$HOME/.lmstudio/bin/lms"

shot() { # <home_template> <state> <WxH> [click_x click_y]
    local state=$2 size=$3 png="$out/$label-$2-$3.png" pid wid
    local run=/tmp/supa-dev-screens # fixed path: the settings page prints it, so before/after must match
    rm -rf "$run" && cp -a "$1" "$run"
    SUPA_DEV_HOME="$run" "$bin" >"$work/$state-$size.log" 2>&1 &
    pid=$!
    wid=$(timeout 30 xdotool search --sync --onlyvisible --name '^Supa Dev$' | head -1) ||
        { cat "$work/$state-$size.log" >&2; exit 1; }
    xdotool windowmove "$wid" 0 0 windowsize "$wid" ${size/x/ }
    sleep "${SETTLE:-2}"
    if [ $# -gt 3 ]; then
        xdotool mousemove --window "$wid" "$4" "$5" sleep 0.3 click 1 sleep 0.3 mousemove 1919 1199
        sleep 1
    fi
    xwd -silent -id "$wid" | xwdtopnm 2>/dev/null | pnmtopng >"$png"
    kill "$pid" && wait "$pid" 2>/dev/null || true
    # Self-check: the capture has the requested size and is not a blank (black) frame.
    [[ "$(pngtopnm "$png" | pnmfile)" == *"${size/x/ by } "* ]] || { echo "wrong size: $png" >&2; exit 1; }
    [ "$(pngtopnm "$png" | ppmhist -noheader | wc -l)" -gt 50 ] || { echo "blank frame: $png" >&2; exit 1; }
    echo "$png"
}

for size in "${MIN_W:-940}x${MIN_H:-680}" 1600x1000; do
    shot "$work/fresh" fresh "$size"
    shot "$work/configured" configured "$size"
    SETTLE=8 shot "$work/home" home "$size"
    [ -z "$settings_xy" ] || shot "$work/configured" settings "$size" $settings_xy
    [ -z "$settings_xy" ] || ! cmp -s "$out/$label-configured-$size.png" "$out/$label-settings-$size.png" ||
        { echo "settings click at '$settings_xy' changed nothing; set SETTINGS_XY" >&2; exit 1; }
done
rm -rf "$work"
