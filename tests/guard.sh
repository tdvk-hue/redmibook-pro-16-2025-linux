#!/usr/bin/env bash
# Shared by the tests that change the real laptop. One at a time, and never on top of a run
# that was cut short: its half-way values would be saved as if they were yours.
# After a run that was cut short:  bash tests/guard.sh restore
C=$HOME/.local/bin/redmi-ctrl
CFG=$HOME/.local/state/redmi-control/config.json
KEEP=$HOME/.local/state/redmi-control/before-laptop-test

# One value from the status saved before the test.
g(){ python3 -Ic 'import json,sys;v=json.load(open(sys.argv[1]))[sys.argv[2]];print(int(v) if isinstance(v,bool) else v)' "$KEEP/status.json" "$1"; }

guard_drop(){ rm -f "$KEEP/config.json" "$KEEP/status.json" "$KEEP/brightness" "$KEEP/pid"; rmdir "$KEEP"; }

# Is the test that made the copy still running, however it was started?
guard_busy(){ local p; p=$(cat "$KEEP/pid" 2>/dev/null) && [[ $p =~ ^[0-9]+$ ]] && { tr '\0' ' ' <"/proc/$p/cmdline"; } 2>/dev/null | grep -qE '(stress|unplug)\.sh'; }

guard_start(){
  if ! mkdir "$KEEP" 2>/dev/null; then
    echo "Another laptop test is running, or one was cut short."
    echo "If none is running, put your settings back with: bash tests/guard.sh restore"
    return 1
  fi
  echo $$ >"$KEEP/pid"
  if ! { cp "$CFG" "$KEEP/config.json" && "$C" status >"$KEEP/status.json" && brightnessctl get >"$KEEP/brightness" &&
         [[ -n $(g volume_pct) && -n $(g perf) && -s $KEEP/brightness ]] && python3 -Ic 'import json,sys;json.load(open(sys.argv[1]))' "$KEEP/config.json"; } 2>/dev/null; then
    echo "Could not save your settings, so nothing was started."; guard_drop; return 1
  fi
  if [[ $(g top_up_once) == 1 ]]; then
    echo "A one-time full charge is under way. Try again when it is done."; guard_drop; return 1
  fi
}

# What still differs from before the test. Empty when all is back.
guard_differs(){
  cmp -s "$KEEP/config.json" "$CFG" || echo -n " config.json"
  "$C" status | python3 -Ic '
import json,sys
old=json.load(open(sys.argv[1])); new=json.load(sys.stdin)
keys="perf auto_ac_profile charge_limit top_up_once display_hz display_color display_vrr auto_brightness true_tone eye_care manual_temp stay_awake touchpad_on audio_mode audio_slot audio_eq audio_tone audio_auto volume_pct speaker_muted mic_pct mic_muted mic_source ai_mic call_clean".split()
if old["ac"]!=new["ac"]: keys=[k for k in keys if k not in ("perf","display_hz")]
print("".join(f" {k}" for k in keys if old.get(k)!=new.get(k)))' "$KEEP/status.json" || echo " status"
}

# Puts everything back. The copy goes last, and only when all is back.
guard_restore(){
  local left try same_ac=0
  [[ $("$C" status | python3 -Ic 'import json,sys;print(int(json.load(sys.stdin)["ac"]))') == "$(g ac)" ]] && same_ac=1
  for try in 1 2; do
    systemctl --user stop redmi-ambient; pkill -TERM -x redmi-ambient; rm -f "$XDG_RUNTIME_DIR/redmi-ambient.ac"
    "$C" display-color "$(g display_color)"; "$C" display-vrr "$(g display_vrr)"
    # With the charger pulled or plugged meanwhile, the background service picks both itself.
    ((same_ac)) && "$C" display-hz "$(g display_hz)"
    "$C" stay-awake "$(g stay_awake)"; "$C" touchpad "$(g touchpad_on)"; "$C" charge-limit "$(g charge_limit)"
    "$C" mic-volume "$(g mic_pct)"; "$C" ai-mic "$(g ai_mic)"; wpctl set-mute @DEFAULT_AUDIO_SOURCE@ "$(g mic_muted)"
    flock "${CFG%/*}/.config.lock" cp "$KEEP/config.json" "$CFG"
    systemctl --user start redmi-ambient; sleep 2.5
    ((same_ac)) && "$C" perf "$(g perf)"; sleep 2.5 # let the background service finish noticing the power mode
    flock "${CFG%/*}/.config.lock" cp "$KEEP/config.json" "$CFG"; pkill -USR1 -x redmi-ambient
    "$C" audio "$([[ $(g audio_mode) == off ]] && echo off || echo on)"
    "$C" volume "$(g volume_pct)"; pactl set-sink-mute @DEFAULT_SINK@ "$(g speaker_muted)"
    brightnessctl -q set "$(cat "$KEEP/brightness")"; sleep .5
    left=$(guard_differs); [[ -z ${left// } ]] && { guard_drop; return 0; }
  done
  echo "WARNING: not put back:$left. Your settings are kept in $KEEP; try: bash tests/guard.sh restore"
  return 1
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  [[ ${1:-} == restore ]] || { echo "Usage: bash tests/guard.sh restore"; exit 2; }
  [[ -d $KEEP ]] || { echo "No settings from a cut-short test to put back."; exit 2; }
  guard_busy && { echo "A laptop test is still running."; exit 2; }
  if ! python3 -Ic 'import json,sys;[json.load(open(f)) for f in sys.argv[1:]]' "$KEEP/config.json" "$KEEP/status.json" 2>/dev/null || [[ ! -s $KEEP/brightness ]]; then
    # Cut short while saving, before anything was changed, or while cleaning up, after all was back.
    guard_drop && echo "That test had nothing to put back. You can run the tests again."; exit
  fi
  guard_restore && echo "Your settings are back."
fi
