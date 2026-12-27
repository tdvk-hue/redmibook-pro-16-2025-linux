#!/usr/bin/env bash
# Simulate unplugging and plugging the charger for the background service:
# it sees a stand-in "charger online" file; everything else is the real laptop.
C=$HOME/.local/bin/redmi-ctrl; D=/sys/devices/platform/redmi_tm2409; bad=0
CFG=$HOME/.local/state/redmi-control/config.json
REAL=/sys/class/power_supply/ADP1/online
[[ $(cat $REAL) == 1 ]] || { echo "Plug in the charger first: without it a chosen power mode is not remembered."; exit 2; }
. "$(dirname "$0")/guard.sh"; guard_start || exit 2
F=$(mktemp); chmod 644 "$F"
now(){ echo "$(cat $D/perf_mode) $(powerprofilesctl get) $(hyprctl monitors -j | python3 -Ic 'import json,sys;print([round(m["refreshRate"]) for m in json.load(sys.stdin) if m["name"]=="eDP-1"][0])')"; }
ok(){ local v; v=$(now); if [[ $v == "$2" ]]; then echo "ok   $1: $v"; else echo "FAIL $1: $v, want $2"; bad=1; fi; }
systemctl --user stop redmi-ambient
run(){ unshare -rm sh -c "mount --bind '$F' /sys/class/power_supply/ADP1/online && exec $HOME/.local/bin/redmi-ambient" & sleep 3; }
stop(){ pkill -TERM -x redmi-ambient; wait 2>/dev/null; }
NOTE=$XDG_RUNTIME_DIR/redmi-ambient.ac
trap 'stop; rm -f "$F"; guard_restore || exit 1' EXIT
"$C" auto-ac 1; "$C" display-hz 165; "$C" perf turbo
echo 1 >"$F"; run; ok "start plugged in" "turbo performance 165"
echo 0 >"$F"; sleep 3; ok unplugged "saver power-saver 120"
echo 1 >"$F"; sleep 3; ok "plugged in" "turbo performance 165"
"$C" display-hz 120; "$C" perf smart; stop; rm -f "$NOTE"; run; ok "login keeps picks" "smart balanced 120"
"$C" display-hz 165; "$C" perf turbo; echo 0 >"$F"; sleep 3; stop; echo 1 >"$F"; run; ok "off on battery, on with charger" "turbo performance 165"
sleep 8; powerprofilesctl set balanced; sleep 3; echo 0 >"$F"; sleep 3; echo 1 >"$F"; sleep 3; ok "pick from system menu survives" "smart balanced 165"
# Omarchy sets its own profile a moment after a charger change.
echo 0 >"$F"; sleep 2.5; powerprofilesctl set balanced; sleep 1.5; ok "Omarchy cannot undo saving power" "saver power-saver 120"
echo 1 >"$F"; sleep 2.5; powerprofilesctl set performance; sleep 1.5; ok "Omarchy cannot undo the pick" "smart balanced 165"
sleep 7; ok "and it is still remembered" "smart balanced 165"
echo quiet >$D/perf_mode; sleep 1; ok "Fn+K style change is followed" "quiet power-saver 165"
[[ $(cat $REAL) == 1 ]] || { echo "FAIL the charger was unplugged during the test; run it again"; bad=1; }
exit $bad
