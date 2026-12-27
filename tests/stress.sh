#!/usr/bin/env bash
# Try every control-center action on the real laptop, compare with what the
# system reports, and put all settings back. Takes about a minute.
# "stress.sh quiet" leaves the sound alone, for when someone is listening.
C=$HOME/.local/bin/redmi-ctrl; D=/sys/devices/platform/redmi_tm2409; B=/sys/class/power_supply/BAT0
CFG=$HOME/.local/state/redmi-control/config.json
SPK=alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink
pass=0; fail=0
ok(){ if [[ "$2" == "$3" ]]; then pass=$((pass+1)); else fail=$((fail+1)); echo "FAIL $1: got '$2', want '$3'"; fi; }
no(){ if "$C" "${@:2}" >/dev/null 2>&1; then fail=$((fail+1)); echo "FAIL $1: accepted"; else pass=$((pass+1)); fi; }
st(){ "$C" status | python3 -Ic 'import json,sys;v=json.load(sys.stdin).get(sys.argv[1]);print(str(v).lower() if isinstance(v,bool) else v)' "$1"; }
mon(){ hyprctl monitors -j | python3 -Ic 'import json,sys;m=[x for x in json.load(sys.stdin) if x["name"]=="eDP-1"][0];v=m[sys.argv[1]];print(round(v) if isinstance(v,float) else v)' "$1"; }
[[ $(cat /sys/class/power_supply/ADP1/online) == 1 ]] || { echo "Plug in the charger first."; exit 2; }
ac0=1; . "$(dirname "$0")/guard.sh"; guard_start || exit 2
lim0=$(cat $B/charge_control_end_threshold)
trap 'guard_restore || exit 1' EXIT

for m in smart turbo extreme quiet saver smart turbo; do
  if [[ $m == extreme && $(cat $D/high_power_ac) == 0 ]]; then no "extreme without charger" perf extreme; continue; fi
  "$C" perf $m; sleep .4; ok "perf $m" "$(cat $D/perf_mode)" $m
  case $m in quiet|saver) p=power-saver;; smart) p=balanced;; *) p=performance;; esac; ok "profile $m" "$(powerprofilesctl get)" $p
  sleep 1.5; ok "Omarchy remembers $m" "$(cat ~/.local/state/omarchy/powerprofiles/$([[ $(cat /sys/class/power_supply/ADP1/online) == 1 ]] && echo ac || echo battery))" $p
done
for p in power-saver:quiet balanced:smart; do powerprofilesctl set ${p%:*}; sleep .4; ok "system ${p%:*}" "$(cat $D/perf_mode)" ${p#*:}; done
for i in $(seq 15); do "$C" perf turbo; "$C" perf smart; done; ok "perf hammer" "$(cat $D/perf_mode)$(powerprofilesctl get)" smartbalanced

if [[ ${1:-} != quiet ]]; then
gain(){ pw-dump | python3 -Ic 'import json,sys
for o in json.load(sys.stdin):
  i=o.get("info") or {}
  if (i.get("props") or {}).get("node.name")=="redmi_dolby_speaker":
    for p in (i.get("params") or {}).get("Props",[]):
      l=p.get("params") or []
      if "fade_wet:Add" in l: print("".join(str(round(l[l.index(f"fade_{n}:Add")+1])) for n in ("main","voice","wet","wide")));sys.exit()'; }
"$C" audio-auto 0
for m in music:1010 movie:1011 game:1010 voice:0110 course:1010 personal:1010 off:1000 dynamic:1010; do "$C" audio ${m%:*}; ok "audio ${m%:*}" "$(gain)" ${m#*:}; ok "audio cfg" "$(st audio_mode)" ${m%:*}; done
"$C" audio off; "$C" audio on; ok "audio on" "$(st audio_mode)" dynamic
"$C" audio-slot 2; ok slot "$(st audio_slot) $(st audio_mode)" "2 personal"
"$C" audio-eq 6 4.5 0 0 0 0 0 0 -3 -12; ok eq "$(st audio_eq)" "[6, 4.5, 0, 0, 0, 0, 0, 0, -3, -12]"
for k in surround dialogue leveler; do "$C" audio-switch $k 0; ok $k "$(st audio_$k)" false; done
"$C" audio-reset; ok reset "$(st audio_eq) $(st audio_leveler)" "[0, 0, 0, 0, 0, 0, 0, 0, 0, 0] true"
"$C" audio movie; "$C" audio-tone warm; ok tone "$(st audio_tone)" warm; "$C" audio-reset; ok "tone reset" "$(st audio_tone)" off
"$C" audio-auto 1; ok auto "$(st audio_auto) $(st audio_mode)" "true movie"; "$C" audio-auto 0; ok "auto off" "$(st audio_auto) $(st audio_playing_mode)" "false movie"
# Where does an app's sound go? A silent stream, first on the speakers, then on another output.
via(){ pw-link -l | awk '/^[^ ]/{n=$1} /\|->/{print n, $2}' | sed -n "s/^$1:[a-z]*_FL \([^:]*\):.*/\1/p" | head -1; }
pactl set-default-sink "$SPK"
pw-cat -p -P '{node.name=ztest}' --raw --rate 48000 --channels 2 --format s16 /dev/zero >/dev/null 2>&1 & z=$!; sleep 1
ok "speakers get the tuning" "$(via ztest) $(via redmi_speaker_tuning_out)" "redmi_dolby_speaker $SPK"
ok "volume is set before the tuning" "$(pactl get-default-sink) $(pactl get-sink-volume $SPK | grep -oE '[0-9]+%' | head -1)" "redmi_dolby_speaker 100%"
n=$(pactl load-module module-null-sink sink_name=ztest_out); pactl move-sink-input "$(pactl list sink-inputs | awk '/^[^\t]/{i=substr($NF,2)} /node.name = "ztest"/{print i}')" ztest_out; sleep .6
ok "other output has no tuning" "$(via ztest)" ztest_out; pactl unload-module "$n"; sleep .8; ok "back on the speakers" "$(via ztest)" redmi_dolby_speaker
vol0=$(st volume_pct); systemctl --user kill -s KILL redmi-dolby; sleep .5; ok "no blast when the tuning dies" "$(pactl get-sink-volume $SPK | grep -oE '[0-9]+%' | head -1)" "$vol0%"
sleep 3.5; ok "same volume afterwards" "$(st volume_pct)" "$vol0"; ok "after a crash" "$(via ztest) $(via redmi_speaker_tuning_out)" "redmi_dolby_speaker $SPK"; kill $z
"$C" volume 20; ok volume "$(st volume_pct)" 20; "$C" mute-toggle; ok mute "$(st speaker_muted)" true; "$C" mute-toggle; ok unmute "$(st speaker_muted)" false
"$C" volume 40; for a in raise lower lower; do omarchy-audio-output-volume $a >/dev/null 2>&1; done; ok "volume keys move the tuning" "$(st volume_pct) $(pactl get-sink-volume $SPK | grep -oE '[0-9]+%' | head -1)" "35 100%"
omarchy-audio-output-volume mute-toggle >/dev/null 2>&1; ok "mute key" "$(st speaker_muted)" true; sleep .3; omarchy-audio-output-volume mute-toggle >/dev/null 2>&1; ok "mute key again" "$(st speaker_muted)" false
n=$(pactl load-module module-null-sink sink_name=ztest_out); sw(){ PATH=$HOME/.local/share/redmi-control/bin:$PATH omarchy-audio-output-switch >/dev/null 2>&1; sleep .3; pactl get-default-sink; }
seen=" "; for i in 1 2 3 4 5 6; do seen+="$(sw) "; done; ok "Shift+Mute reaches the other output and comes back" "$([[ $seen == *ztest_out*redmi_dolby_speaker* || $seen == *redmi_dolby_speaker*ztest_out* ]] && echo yes)" yes; pactl unload-module "$n"; pactl set-default-sink redmi_dolby_speaker; sleep .3
"$C" mic-volume 70; ok mic "$(st mic_pct)" 70; "$C" mic-toggle; sleep .8; ok micmute "$(st mic_muted)$(cat /sys/class/leds/redmi::micmute/brightness)" true1; "$C" mic-toggle; sleep .8; ok micopen "$(st mic_muted)$(cat /sys/class/leds/redmi::micmute/brightness)" false0
"$C" call-clean 1; ok callclean "$(st call_clean)" true; "$C" call-clean 0; ok callcleanoff "$(st call_clean)" false
"$C" ai-mic 1; ok aimic "$(st ai_mic) $(pactl get-default-source)" "true redmi_ai_mic"; "$C" ai-mic 0; ok aimicoff "$(st ai_mic) $(pactl get-default-source | grep -c HiFi__Mic1)" "false 1"
fi

"$C" display-hz 120; sleep 1; ok hz "$(mon refreshRate)" 120; "$C" display-hz 165; sleep 1; ok hz "$(mon refreshRate)" 165
for v in 2 1 0; do "$C" display-vrr $v; ok vrr "$(hyprctl getoption misc:vrr -j | python3 -Ic 'import json,sys;print(json.load(sys.stdin)["int"])')" $v; done
for c in edid vivid; do "$C" display-color $c; sleep .7; ok color "$(st display_color) $(mon currentFormat)" "$c XRGB2101010"; done; ok scale "$(mon scale)" "$(python3 -Ic 'import json,sys;v=json.load(open(sys.argv[1]))["display_scale"];print(round(v) if isinstance(v,float) else v)' "$KEEP/config.json")"
ok "hypr errors" "$(hyprctl configerrors | tr -d '[:space:]' | sed 's/noerrors//')" ""
"$C" brightness 40; ok bright "$(st brightness_pct)" 40; "$C" brightness 60; ok bright "$(st brightness_pct)" 60

"$C" temp 5000; sleep .8; ok temp "$(st applied_k) $(st true_tone) $(st eye_care)" "5000 false false"
"$C" ambient eye_care 1; sleep .8; ok eye "$(st applied_k) $(st manual_temp)" "4000 0"; ok "really applied" "$(hyprctl hyprsunset temperature | tr -dc 0-9)" 4000
pkill -KILL -x hyprsunset; sleep 4; ok "warmth survives a crash" "$(hyprctl hyprsunset temperature | tr -dc 0-9)" 4000
hyprctl hyprsunset temperature 6500 >/dev/null; sleep 3; ok "night light turned off elsewhere shows" "$(st eye_care) $(st applied_k)" "false None"
"$C" ambient eye_care 1; sleep .8
"$C" ambient true_tone 1; sleep .8; ok "true tone takes over" "$(st true_tone) $(st eye_care) $(( $(st applied_k) >= 4850 ))" "true false 1"
"$C" ambient true_tone 0; sleep .8; ok neutral "$(st applied_k)" None; hyprctl hyprsunset temperature 4300 >/dev/null; sleep 2.5; ok "warmth from elsewhere shows" "$(st applied_k)" 4300; "$C" temp 6500; sleep .8; ok "and can be cleared" "$(st applied_k)" None
"$C" ambient auto_brightness 1; sleep .5; ok autobl "$(st auto_brightness)" true; "$C" ambient auto_brightness 0

for v in 0 1; do "$C" touchpad $v; ok touchpad "$(st touchpad_on)" "$([[ $v == 1 ]] && echo true || echo false)"; "$C" stay-awake $v; ok awake "$(st stay_awake)" "$([[ $v == 1 ]] && echo true || echo false)"; done
for l in 60 80 100 "$lim0"; do "$C" charge-limit $l; sleep .3; ok limit "$(cat $B/charge_control_end_threshold)" $l; done
"$C" top-up-once 1; sleep .5; ok topup "$(st top_up_once) $(cat $B/charge_control_end_threshold)" "true 100"; "$C" top-up-once 1; ok "topup twice" "$(st top_up_once)" true; "$C" top-up-once 0; sleep .5; ok "topup off" "$(st top_up_once) $(cat $B/charge_control_end_threshold)" "false $lim0"
"$C" charge-limit 80; "$C" top-up-once 1; ok "own limit shown meanwhile" "$(st charge_limit)" 80; omarchy battery limit on >/dev/null 2>&1; sleep 3; ok "own limit back when full" "$(cat $B/charge_control_end_threshold)" 80; "$C" charge-limit "$lim0"

no badperf perf foo; no badaudio audio foo; no badeq audio-eq 13 0 0 0 0 0 0 0 0 0; no shorteq audio-eq 1 2 3; no badslot audio-slot 4; no badswitch audio-switch bass 1; no badtone audio-tone bright; no badnan volume NaN; no badhz display-hz 60; no badtemp temp 9000; no badlimit charge-limit 10; no badamb ambient foo 1; no none nothing
if [[ ${1:-} != quiet ]]; then
for i in $(seq 20); do "$C" ambient true_tone $((i%2)) & "$C" audio-eq $((i%4)) 1 1 1 1 1 1 1 1 1 & "$C" display-vrr 0 >/dev/null & done; wait
ok "no lost settings" "$(python3 -Ic 'import json,sys;c=json.load(open(sys.argv[1]));print(c["audio_eq%d"%c["audio_slot"]][1:]==[1]*9,len(c))' $CFG)" "True 29"
fi
"$C" perf quiet; systemctl --user restart redmi-ambient; sleep 2.5; ok "restart changes nothing" "$(cat $D/perf_mode) $(st perf_ui)" "quiet quiet"
for s in redmi-dolby redmi-ambient; do ok $s "$(systemctl --user is-active $s)" active; done; ok keys "$(systemctl is-active redmi-settings-key)" active
M=/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw; I=/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw
sleep 1.5; "$C" perf saver; sleep 1.5; ok "saver keeps 28 W" "$(cat $M)" 28000000; "$C" perf turbo
# Heat protection moves the firmware's own limit all the time, and ours follows once a second.
# So for five seconds ours must stay high and never be out of step for more than a second.
sleep 2; row=0 bad=0 seen=
for i in $(seq 10); do m=$(cat $M) f=$(cat $I) d=$((m - f)); seen+=" $((m / 1000000))/$((f / 1000000))"
  if ((${d#-} < 3000000)); then row=0; else row=$((row + 1)); fi
  ((row > 2 || m <= 40000000)) && bad=1; sleep .5; done
ok "turbo raises the limit and it follows" "$bad" 0; ((bad)) && echo "  ours/firmware in W:$seen"
[[ $(cat /sys/class/power_supply/ADP1/online) == "$ac0" ]] || ok "charger left alone during the test" changed same
echo "passed $pass, failed $fail"; exit $((fail>0))
