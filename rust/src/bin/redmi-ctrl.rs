//! redmi-ctrl: Hardened, zero-dependency Rust hardware, Dolby DSP, 10-bit display
//! & ambient controller for Xiaomi REDMI Book Pro 16 2025 (TM2409).
use redmibook::{autoprofile, callclean};
use redmibook::config::{eq_step, AmbientTelemetry, Config, Slot};
use redmibook::display::apply_display;
use redmibook::dolby::{self, TUNING_SINK};
use redmibook::fir;
use redmibook::json::JsonBuilder;
use redmibook::sys::{
    self, BAT_CAP, BAT_LIMIT, BAT_STATUS, MIC_SOURCE, SPEAKER_SINK, SYS_DEV,
};
use redmibook::tone::TONES;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

fn run_quiet(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_capture(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .args(args)
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok().map(|s| s.trim().to_string())
}

fn sink_volume(sink: &str) -> Option<i64> {
    run_capture("pactl", &["get-sink-volume", sink])?
        .split_whitespace()
        .find_map(|t| t.strip_suffix('%')?.parse().ok())
}

fn sink_muted(sink: &str) -> bool {
    run_capture("pactl", &["get-sink-mute", sink]).is_some_and(|s| s.contains("yes"))
}

/// Volume is set before the tuning, so it does not hold the bass back at low
/// volume as if it were played loud. The speakers themselves stay at 100 %.
fn volume_before_tuning() {
    let _ = fs::remove_file(sys::speaker_volume_pending_path());
    let Some(vol) = sink_volume(SPEAKER_SINK) else {
        return; // headphones in
    };
    let muted = sink_muted(SPEAKER_SINK);
    // Both may have been turned down. Taking the lower one can never make it louder.
    let before = sink_volume(TUNING_SINK).unwrap_or(100);
    if vol < before && !run_quiet("pactl", &["set-sink-volume", TUNING_SINK, &format!("{vol}%")]) {
        return;
    }
    if muted && !run_quiet("pactl", &["set-sink-mute", TUNING_SINK, "1"]) {
        return;
    }
    run_quiet("pactl", &["set-sink-volume", SPEAKER_SINK, "100%"]);
    run_quiet("pactl", &["set-sink-mute", SPEAKER_SINK, "0"]);
}

/// The tuning's last volume and mute, from WirePlumber's own memory.
fn remembered_volume(state: &str) -> Option<(i64, bool)> {
    let line = state
        .lines()
        .find_map(|l| l.strip_prefix(r"Audio/Sink:media.name:REDMI\sBook\sDolby\sSpeakers="))?;
    let j = redmibook::json::parse(line)?;
    let linear = j.get("channelVolumes")?.as_arr()?.first()?.as_f64()?;
    let muted = j.get("mute").and_then(|v| v.as_bool()).unwrap_or(false);
    Some(((linear.max(0.0).cbrt() * 100.0).round().clamp(0.0, 100.0) as i64, muted))
}

/// The tuning stopped: without this the speakers would play at 100 %. With headphones
/// in they are not there; redmi-ambient then runs this again when they are back.
fn volume_after_tuning() {
    let pending = sys::speaker_volume_pending_path();
    let Some(now) = sink_volume(SPEAKER_SINK) else {
        let _ = sys::wr_atomic_str(pending, "1");
        return;
    };
    let _ = fs::remove_file(pending);
    if now < 100 {
        return; // already turned down
    }
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| sys::home_dir().join(".local/state"))
        .join("wireplumber/stream-properties");
    let (vol, muted) = std::fs::read_to_string(state)
        .ok()
        .and_then(|t| remembered_volume(&t))
        .unwrap_or((30, false));
    run_quiet("pactl", &["set-sink-volume", SPEAKER_SINK, &format!("{vol}%")]);
    run_quiet("pactl", &["set-sink-mute", SPEAKER_SINK, if muted { "1" } else { "0" }]);
}

fn wait_for_tuning() -> Result<(), String> {
    if (0..40).any(|_| {
        thread::sleep(Duration::from_millis(50));
        sink_volume(TUNING_SINK).is_some()
    }) {
        Ok(())
    } else {
        Err("the speaker tuning did not start (redmi-dolby.service)".into())
    }
}

fn update_config(change: impl FnOnce(&mut Config)) -> Result<Config, String> {
    Config::update(change).map_err(|e| format!("save config failed: {e}"))
}

fn wake() -> Result<(), String> {
    if sys::wake_ambient() {
        Ok(())
    } else {
        Err("redmi-ambient.service is not running".into())
    }
}

fn on_ac() -> bool {
    sys::rd_trim(sys::AC_ONLINE).as_deref() == Some("1")
}

/// Run a command that must succeed for the action to count as done.
fn must(bin: &str, args: &[&str]) -> Result<(), String> {
    if run_quiet(bin, args) {
        Ok(())
    } else {
        Err(format!("{bin} {} failed", args.join(" ")))
    }
}

/// Let the speakers follow the saved settings.
fn push_audio(force_restart: bool) -> Result<(), String> {
    let _lock = dolby::lock().map_err(|e| format!("audio lock failed: {e}"))?;
    let live = dolby::apply().map_err(|e| format!("write dolby conf failed: {e}"))?;
    if force_restart || !live {
        run_quiet("systemctl", &["--user", "restart", "redmi-dolby.service"]);
        wait_for_tuning()?;
        volume_before_tuning();
    }
    Ok(())
}

/// Save a mode the user picked by hand.
fn pick_mode(c: &mut Config, mode: &str) {
    if mode != "off" {
        c.audio_last = mode.into();
        autoprofile::hold();
    }
    c.audio_mode = mode.into();
}

/// Change the personal profile in use.
fn edit_slot(change: impl FnOnce(&mut Slot)) -> Result<(), String> {
    update_config(|c| change(&mut c.slots[c.audio_slot]))?;
    push_audio(false)
}

fn resolve_volume_sink() -> String {
    let s = run_capture("pactl", &["get-default-sink"]).unwrap_or_default();
    if s.is_empty() {
        "@DEFAULT_SINK@".to_string()
    } else {
        s
    }
}

/// Outputs ("sinks") or microphones ("sources") with nothing plugged in, separated by
/// spaces (names have none).
fn absent(what: &str) -> String {
    let Some(j) = run_capture("pactl", &["-f", "json", "list", what])
        .and_then(|t| redmibook::json::parse(&t))
    else {
        return String::new();
    };
    let mut out = Vec::new();
    for s in j.as_arr().into_iter().flatten() {
        let (Some(name), Some(ports)) = (
            s.get("name").and_then(|v| v.as_str()),
            s.get("ports").and_then(|v| v.as_arr()),
        ) else {
            continue;
        };
        let absent = |p: &redmibook::json::Json| {
            p.get("availability").and_then(|v| v.as_str()) == Some("not available")
        };
        if !ports.is_empty() && ports.iter().all(absent) {
            out.push(name.to_string());
        }
    }
    out.join(" ")
}

fn audio_io_status() -> (bool, String, i64, bool, i64, bool) {
    let sink = run_capture("pactl", &["get-default-sink"]).unwrap_or_default();
    let on_spk = sink == "redmi_dolby_speaker" || sink == SPEAKER_SINK || sink.is_empty();
    let vol_sink = if sink.is_empty() {
        "@DEFAULT_SINK@".to_string()
    } else {
        sink.clone()
    };
    let mut vol = 50i64;
    if let Some(vout) = run_capture("pactl", &["get-sink-volume", &vol_sink]) {
        for tok in vout.split_whitespace() {
            if let Some(num) = tok.strip_suffix('%') {
                if let Ok(n) = num.parse::<i64>() {
                    vol = n.clamp(0, 150);
                    break;
                }
            }
        }
    }
    let spk_muted = run_capture("pactl", &["get-sink-mute", &vol_sink])
        .map(|s| s.to_ascii_lowercase().contains("yes"))
        .unwrap_or(false);
    let mut mic_vol = 100i64;
    let mut mic_muted = false;
    if let Some(mout) = run_capture("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]) {
        mic_muted = mout.contains("[MUTED]");
        if let Some(idx) = mout.find("Volume:") {
            if let Some(tok) = mout[idx + 7..].split_whitespace().next() {
                if let Ok(v) = tok.parse::<f64>() {
                    if v.is_finite() {
                        mic_vol = (v * 100.0).round().clamp(0.0, 150.0) as i64;
                    }
                }
            }
        }
    }
    (on_spk, sink, vol, spk_muted, mic_vol, mic_muted)
}

fn cmd_status(fast: bool) {
    let cfg = Config::load();
    let perf = sys::rd_trim(format!("{SYS_DEV}/perf_mode")).unwrap_or_else(|| "smart".into());
    let ac_online = sys::rd_trim(sys::AC_ONLINE).as_deref() == Some("1");
    let high_ac = sys::rd_trim(format!("{SYS_DEV}/high_power_ac")).as_deref() == Some("1");
    let home = sys::home_dir();
    let stay_awake = home.join(".local/state/omarchy/indicators/stay-awake").exists();
    let top_up_once = sys::top_up_note().exists();
    let touchpad_on = !home
        .join(".local/state/omarchy/toggles/hypr/touchpad-disabled-name")
        .exists();
    let has_mic_led = PathBuf::from("/sys/class/leds/redmi::micmute").exists();
    let has_driver = PathBuf::from(SYS_DEV).is_dir();
    // During a top-up this is the limit it goes back to.
    let charge_limit = if top_up_once && cfg.charge_limit > 0 {
        cfg.charge_limit
    } else {
        sys::rd_i64(BAT_LIMIT).unwrap_or(100)
    };
    let bat_pct = sys::rd_i64(BAT_CAP).unwrap_or(0);
    let bat_status = sys::rd_trim(BAT_STATUS).unwrap_or_default();
    let temps = sys::hwmon_temps();
    let (gpu_mhz, gpu_max_mhz) = sys::gpu_freqs();
    let (ram_used, ram_free, ram_total, ram_pct) = sys::ram_info();
    let bat = sys::battery_details();
    let (power_w, psys_w, charge_w) = sys::live_power_info();
    let (bl_pct, bl_nits) = sys::brightness_info();
    let amb = AmbientTelemetry::load();
    // Monitor info over Unix socket is < 0.5 ms — always read truth, never spoof.
    let mon = sys::current_monitor_info(cfg.display_hz);

    let perf_ui = match perf.as_str() {
        "quiet" | "saver" | "turbo" | "extreme" => perf.as_str(),
        _ => "smart",
    };

    let playing = dolby::playing_mode(&cfg);
    let slot = &cfg.slots[cfg.audio_slot];
    let mut j = JsonBuilder::new();
    j.str("perf", &perf)
        .str("perf_ui", perf_ui)
        .bool("high_ac", high_ac)
        .bool("ac", ac_online)
        .opt_i64("cpu_temp", temps.cpu)
        .opt_i64("nvme_temp", temps.nvme_max)
        .opt_i64("nvme1_temp", temps.nvme1)
        .opt_i64("nvme2_temp", temps.nvme2)
        .opt_i64("wifi_temp", temps.wifi)
        .opt_f64("cpu_ghz", sys::cpu_ghz())
        .opt_i64("gpu_mhz", gpu_mhz)
        .i64("gpu_max_mhz", gpu_max_mhz)
        .opt_f64("ram_used_gb", ram_used)
        .opt_f64("ram_free_gb", ram_free)
        .opt_f64("ram_total_gb", ram_total)
        .opt_i64("ram_pct", ram_pct)
        .opt_f64("power_w", power_w)
        .opt_f64("psys_w", psys_w)
        .f64("charge_w", charge_w)
        .opt_i64("pl1_w", sys::cpu_pl1_w())
        .i64("bat_pct", bat_pct)
        .str("bat_status", &bat_status)
        .opt_f64("bat_health_pct", bat.health_pct)
        .opt_f64("bat_full_wh", bat.full_wh)
        .opt_f64("bat_design_wh", bat.design_wh)
        .opt_f64("bat_volts", bat.volts)
        .str("bat_model", &bat.model)
        .bool("stay_awake", stay_awake)
        .bool("touchpad_on", touchpad_on)
        .bool("has_mic_led", has_mic_led)
        .bool("has_driver", has_driver)
        .bool("auto_ac_profile", cfg.auto_ac_profile)
        .i64("charge_limit", charge_limit)
        .bool("top_up_once", top_up_once)
        .str("audio_mode", &cfg.audio_mode)
        .str("audio_playing_mode", &playing)
        .bool("audio_auto", cfg.audio_auto)
        .bool("call_clean", cfg.call_clean)
        .i64("audio_slot", cfg.audio_slot as i64 + 1)
        .list("audio_eq", slot.eq)
        .bool("audio_surround", slot.surround)
        .bool("audio_dialogue", slot.dialogue)
        .bool("audio_leveler", slot.leveler)
        .opt_str("audio_tone", dolby::tone_of(&cfg, &playing))
        .list("audio_curve", dolby::curve(&cfg).map(|v| (v * 100.0).round() / 100.0))
        .i64("display_hz", mon.hz)
        .bool("bit10", mon.bit10)
        .str("display_color", &cfg.display_color)
        .i64("display_vrr", cfg.display_vrr)
        .i64("brightness_pct", bl_pct)
        .i64("brightness_nits", bl_nits)
        .bool("auto_brightness", cfg.auto_brightness)
        .bool("true_tone", cfg.true_tone)
        .bool("eye_care", cfg.eye_care)
        .i64("manual_temp", cfg.manual_temp)
        .opt_f64("lux", amb.lux)
        .opt_i64("kelvin", amb.kelvin)
        .opt_i64("applied_k", amb.applied_k)
        .bool("has_ambient", amb.has_sensor);

    // On `--fast`, omit PipeWire subprocess fields (QML already reads them natively at 0 ms
    // and merges `--fast` telemetry patches without clobbering PipeWire/service state).
    if !fast {
        let (on_speakers, sink_name, vol_pct, spk_muted, mic_pct, mic_muted) = audio_io_status();
        j.bool("ai_mic", ai_mic_in_use())
            .bool("mic_muted", mic_muted)
            .i64("mic_pct", mic_pct)
            .bool("on_speakers", on_speakers)
            .str("sink", &sink_name)
            .str("absent_sinks", &absent("sinks"))
            .str("absent_sources", &absent("sources"))
            .str("mic_source", &chosen_mic())
            .i64("volume_pct", vol_pct)
            .bool("speaker_muted", spk_muted);
    }

    println!("{}", j.finish());
}

const AI_MIC: &str = "redmi_ai_mic";

fn chosen_mic_note() -> PathBuf {
    sys::state_dir().join("mic-before-ai")
}

/// Whether noise removal is what apps record from.
fn ai_mic_in_use() -> bool {
    run_capture("pactl", &["get-default-source"]).as_deref() == Some(AI_MIC)
}

/// The microphone noise removal really listens to, as PipeWire has linked it. The chosen
/// one may be unplugged.
fn cleaned_mic() -> Option<String> {
    let links = run_capture("pw-link", &["-l"])?;
    let mut lines = links.lines().skip_while(|l| !l.starts_with("redmi_ai_mic_in:")).skip(1);
    let from = lines.next()?.trim().strip_prefix("|<- ")?;
    Some(from.rsplit_once(':')?.0.into())
}

/// The microphone in use, also when noise removal stands in front of it.
fn chosen_mic() -> String {
    let now = run_capture("pactl", &["get-default-source"]).unwrap_or_default();
    if !now.is_empty() && now != AI_MIC {
        return now;
    }
    if let Some(mic) = cleaned_mic() {
        return mic;
    }
    // Nothing records, so nothing is linked: the chosen one, if it is there.
    let there = run_capture("pactl", &["list", "short", "sources"]).unwrap_or_default();
    sys::rd_trim(chosen_mic_note())
        .filter(|m| there.lines().any(|l| l.split('\t').nth(1) == Some(m)))
        .unwrap_or_else(|| MIC_SOURCE.into())
}

/// Start noise removal on this microphone.
fn ai_mic_on(mic: &str) -> Result<(), String> {
    let conf = sys::cfg_dir().join("ai-mic-pipewire.conf");
    let old = fs::read_to_string(&conf).map_err(|e| format!("{}: {e}", conf.display()))?;
    let new: String = old
        .lines()
        .map(|l| match l.split_once("target.object") {
            Some((indent, _)) => format!("{indent}target.object  = \"{mic}\"\n"),
            None => format!("{l}\n"),
        })
        .collect();
    sys::wr_atomic_str(&conf, &new).map_err(|e| format!("{}: {e}", conf.display()))?;
    let _ = sys::wr_atomic_str(chosen_mic_note(), mic);
    run_quiet("systemctl", &["--user", "enable", "redmi-ai-mic.service"]);
    if !run_quiet("systemctl", &["--user", "restart", "redmi-ai-mic.service"]) {
        return Err("failed to start redmi-ai-mic.service".into());
    }
    let ready = (0..40).any(|_| {
        thread::sleep(Duration::from_millis(50));
        run_quiet("pactl", &["set-default-source", AI_MIC])
    });
    if ready { Ok(()) } else { Err("noise removal did not start".into()) }
}

fn mic_muted() -> &'static str {
    let volume = run_capture("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]);
    if volume.is_some_and(|s| s.contains("[MUTED]")) { "1" } else { "0" }
}

fn cmd_ai_mic(enable: bool) -> Result<(), String> {
    let muted = mic_muted();
    let mic = chosen_mic();
    if enable {
        ai_mic_on(&mic)?;
        run_quiet("pactl", &["set-source-mute", AI_MIC, muted]);
    } else {
        // Back to the mic behind it; leave a mic chosen since then alone.
        if !run_quiet("pactl", &["set-default-source", &mic]) {
            run_quiet("pactl", &["set-default-source", MIC_SOURCE]);
        }
        run_quiet("systemctl", &["--user", "disable", "--now", "redmi-ai-mic.service"]);
        run_quiet("pactl", &["set-source-mute", &mic, muted]);
    }
    run_quiet("pactl", &["set-source-mute", MIC_SOURCE, muted]);
    update_config(|c| c.ai_mic = enable)?;
    Ok(())
}

fn cmd_mic_source(name: &str) -> Result<(), String> {
    let known = run_capture("pactl", &["list", "short", "sources"]).unwrap_or_default();
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || "._:+-".contains(c));
    if !plain || name == AI_MIC || name.ends_with(".monitor")
        || !known.lines().any(|l| l.split('\t').nth(1) == Some(name))
    {
        return Err(format!("unknown microphone: {name}"));
    }
    let muted = mic_muted();
    if ai_mic_in_use() {
        ai_mic_on(name)?;
        run_quiet("pactl", &["set-source-mute", AI_MIC, muted]);
    } else {
        must("pactl", &["set-default-source", name])?;
    }
    must("pactl", &["set-source-mute", name, muted])
}

/// Limits above 95 mean none: the battery would never rest.
fn cmd_charge_limit(pct: i64) -> Result<(), String> {
    let pct = if pct >= 100 { 100 } else { pct.min(95) };
    let _ = fs::remove_file(sys::top_up_note());
    // UPower only remembers whether there is a limit, and acts on it when it starts.
    if (pct < 100) != (sys::rd_i64(BAT_LIMIT).unwrap_or(100) < 100) {
        run_quiet("omarchy", &["battery", "limit", if pct < 100 { "on" } else { "off" }]);
    }
    sys::set_charge_limit(pct).map_err(|e| format!("failed to write the charge limit: {e}"))?;
    update_config(|c| c.charge_limit = pct)?;
    Ok(())
}

/// Charge to 100 % this once. Omarchy ends it when the battery is full, with a limit of its
/// own; redmi-ambient then puts the chosen one back.
fn cmd_top_up(want: bool) -> Result<(), String> {
    let now = sys::rd_i64(BAT_LIMIT).unwrap_or(100);
    if want && !sys::top_up_note().exists() && now < 100 {
        update_config(|c| c.charge_limit = now)?;
    }
    must("omarchy", &["battery", "limit", if want { "once" } else { "on" }])?;
    let chosen = Config::load().charge_limit;
    if !want && chosen > 0 {
        sys::set_charge_limit(chosen).map_err(|e| format!("failed to write the charge limit: {e}"))?;
    }
    Ok(())
}

/// Change the screen first and save the setting only when that worked.
fn show(what: &str, change: impl Fn(&mut Config)) -> Result<(), String> {
    let mut cfg = Config::load();
    change(&mut cfg);
    if !apply_display(&cfg, what) {
        return Err(format!("Hyprland did not accept the {what} change"));
    }
    update_config(change).map(|_| ())
}

/// Ask redmi-ambient for a neutral screen even if something else made it warm.
fn ask_neutral() {
    let _ = sys::wr_atomic_str(sys::neutral_request_path(), "1");
}

fn parse_finite_f64(s: &str, name: &str) -> Result<f64, String> {
    let v: f64 = s.parse().map_err(|_| format!("invalid {name}: {s}"))?;
    if !v.is_finite() {
        return Err(format!("non-finite {name}: {s}"));
    }
    Ok(v)
}

fn parse_i64(s: &str, name: &str) -> Result<i64, String> {
    s.parse::<i64>().map_err(|_| format!("invalid {name}: {s}"))
}

fn parse_bool(s: &str, name: &str) -> Result<bool, String> {
    match s {
        "1" | "true" | "on" => Ok(true),
        "0" | "false" | "off" => Ok(false),
        _ => Err(format!("invalid boolean for {name}: {s} (expected 1|0|true|false|on|off)")),
    }
}

fn run_cli(args: &[String]) -> Result<(), String> {
    if args.is_empty() || args[0] == "status" {
        let fast = args.iter().skip(1).any(|a| a == "--fast");
        cmd_status(fast);
        return Ok(());
    }
    match (args[0].as_str(), args.len()) {
        ("perf", 2) => {
            let m = args[1].as_str();
            if !matches!(m, "quiet" | "saver" | "smart" | "turbo" | "extreme") {
                return Err(format!("unknown perf mode: {m}"));
            }
            sys::set_perf(m).map_err(|e| format!("perf write failed: {e}"))?;
            // Remember the pick, so the next login or plug-in brings it back.
            if on_ac() && m != "saver" {
                update_config(|c| c.ac_perf = m.into())?;
            }
        }
        ("audio", n) if n >= 2 => {
            let mode = args[1].as_str();
            if mode != "on" && !dolby::MODES.contains(&mode) {
                return Err(format!("unknown audio mode: {mode}"));
            }
            update_config(|c| match mode {
                // On and off leave the automatic pick alone: it is not another choice of mode.
                "on" if c.audio_mode == "off" => c.audio_mode = c.audio_last.clone(),
                "on" => {}
                _ => pick_mode(c, mode),
            })?;
            push_audio(args[2..].iter().any(|a| a == "--restart"))?;
            volume_before_tuning();
        }
        ("audio-slot", 2) => {
            let n = parse_i64(&args[1], "audio-slot")?;
            if !(1..=3).contains(&n) {
                return Err(format!("no such personal profile: {n} (expected 1|2|3)"));
            }
            update_config(|c| {
                c.audio_slot = n as usize - 1;
                pick_mode(c, "personal");
            })?;
            push_audio(false)?;
        }
        ("audio-eq", 11) => {
            let mut eq = [0.0; 10];
            for (to, arg) in eq.iter_mut().zip(&args[1..]) {
                *to = eq_step(parse_finite_f64(arg, "equaliser band")?)
                    .ok_or_else(|| format!("equaliser band out of range: {arg} (expected -12..12)"))?;
            }
            edit_slot(|s| s.eq = eq)?;
        }
        ("audio-switch", 3) => {
            let on = parse_bool(&args[2], "audio-switch")?;
            match args[1].as_str() {
                "surround" => edit_slot(|s| s.surround = on)?,
                "dialogue" => edit_slot(|s| s.dialogue = on)?,
                "leveler" => edit_slot(|s| s.leveler = on)?,
                other => {
                    return Err(format!("unknown switch: {other} (expected surround|dialogue|leveler)"))
                }
            }
        }
        ("audio-tone", 2) => {
            let Some(tone) = TONES.into_iter().find(|t| *t == args[1]) else {
                return Err(format!("unknown tone: {} (expected {})", args[1], TONES.join("|")));
            };
            let mut refused = None;
            update_config(|c| {
                let mode = dolby::playing_mode(c);
                match dolby::TONE_MODES.iter().position(|(m, ..)| *m == mode) {
                    Some(i) => c.tones[i] = tone,
                    None => refused = Some(mode),
                }
            })?;
            if let Some(mode) = refused {
                return Err(format!("the {mode} mode has no tone to choose"));
            }
            push_audio(false)?;
        }
        ("audio-auto", 2) => {
            let on = parse_bool(&args[1], "audio-auto")?;
            update_config(|c| {
                if c.audio_auto != on {
                    autoprofile::forget();
                }
                c.audio_auto = on;
            })?;
            push_audio(false)?;
            wake()?;
        }
        ("audio-apply", 1) => push_audio(true)?,
        // Run by redmi-dolby.service.
        ("tuning-started", 1) => {
            wait_for_tuning()?;
            // It starts with what the file says, which may be older than the settings.
            // Whoever holds the lock is restarting it and has just written the file.
            if let Some(_lock) = dolby::try_lock() {
                dolby::apply().map_err(|e| format!("write dolby conf failed: {e}"))?;
            }
            volume_before_tuning();
        }
        ("tuning-stopped", 1) => volume_after_tuning(),
        ("audio-reset", 1) => {
            update_config(|c| {
                let mode = dolby::playing_mode(c);
                if mode == "personal" {
                    c.slots[c.audio_slot] = Slot::default();
                } else if let Some(i) = dolby::TONE_MODES.iter().position(|(m, ..)| *m == mode) {
                    c.tones[i] = dolby::TONE_MODES[i].2;
                }
            })?;
            push_audio(false)?;
        }
        ("volume", 2) => {
            let pct = parse_finite_f64(&args[1], "volume")?.round().clamp(0.0, 100.0) as i64;
            let vs = resolve_volume_sink();
            must("pactl", &["set-sink-mute", &vs, "0"])?;
            must("pactl", &["set-sink-volume", &vs, &format!("{pct}%")])?;
        }
        ("mute-toggle", 1) => {
            let vs = resolve_volume_sink();
            must("pactl", &["set-sink-mute", &vs, "toggle"])?;
        }
        ("mic-toggle", 1) => {
            must("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])?;
            if let Some(out) = run_capture("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]) {
                let m = if out.contains("[MUTED]") { "1" } else { "0" };
                run_quiet("pactl", &["set-source-mute", MIC_SOURCE, m]);
            }
        }
        ("mic-volume", 2) => {
            let pct = parse_finite_f64(&args[1], "mic-volume")?.round().clamp(0.0, 100.0) as i64;
            must("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "0"])?;
            must("wpctl", &["set-volume", "@DEFAULT_AUDIO_SOURCE@", &format!("{pct}%")])?;
        }
        ("mic-source", 2) => cmd_mic_source(&args[1])?,
        ("ai-mic", 2) => cmd_ai_mic(parse_bool(&args[1], "ai-mic")?)?,
        ("call-clean", 2) => {
            let on = parse_bool(&args[1], "call-clean")?;
            if on && callclean::plugin().is_none() {
                return Err("the noise filter is not installed (noise-suppression-for-voice)".into());
            }
            update_config(|c| c.call_clean = on)?;
            wake()?;
        }
        ("auto-ac", 2) => {
            let on = parse_bool(&args[1], "auto-ac")?;
            update_config(|c| c.auto_ac_profile = on)?;
            wake()?;
        }
        ("brightness", 2) => {
            let pct = parse_finite_f64(&args[1], "brightness")?.round().clamp(4.0, 100.0) as i64;
            must("brightnessctl", &["-q", "set", &format!("{pct}%")])?;
        }
        ("temp", 2) => {
            let k = parse_finite_f64(&args[1], "temp")?.round() as i64;
            if !(3000..=6500).contains(&k) {
                return Err(format!("temp out of range: {k} (expected 3000..6500)"));
            }
            update_config(|c| {
                c.manual_temp = if k >= 6450 { 0 } else { k.clamp(3000, 6400) };
                c.true_tone = false;
                c.eye_care = false;
            })?;
            if k >= 6450 {
                ask_neutral();
            }
            wake()?;
        }
        ("display-hz", 2) => {
            let hz = parse_i64(&args[1], "display-hz")?;
            if !matches!(hz, 120 | 165) {
                return Err(format!("unsupported refresh rate: {hz} (expected 120 or 165)"));
            }
            let ac = on_ac();
            show("hz", |c| {
                c.display_hz = hz;
                if ac {
                    c.ac_hz = hz;
                }
            })?;
        }
        ("display-scale", 2) => {
            let s = parse_finite_f64(&args[1], "display-scale")?;
            if !(1.0..=3.0).contains(&s) {
                return Err(format!("scale out of range: {s} (expected 1.0..3.0)"));
            }
            show("scale", |c| c.display_scale = (s * 100.0).round() / 100.0)?;
        }
        ("display-color", 2) => {
            let color = match args[1].as_str() {
                "edid" => "edid",
                "vivid" | "dcip3" => "vivid",
                other => return Err(format!("unsupported display-color: {other} (expected vivid|edid)")),
            };
            show("color", |c| c.display_color = color.into())?;
        }
        ("display-vrr", 2) => {
            let vrr = parse_i64(&args[1], "display-vrr")?;
            if !matches!(vrr, 0 | 1 | 2) {
                return Err(format!("invalid display-vrr: {vrr} (expected 0|1|2)"));
            }
            show("vrr", |c| c.display_vrr = vrr)?;
        }
        ("display-apply", 1) => show("all", |_| {})?,
        ("stay-awake", 2) => {
            let mode = if parse_bool(&args[1], "stay-awake")? { "stay-awake" } else { "allow-idle" };
            must("omarchy", &["toggle", "idle", mode])?;
        }
        ("touchpad", 2) => {
            let mode = if parse_bool(&args[1], "touchpad")? { "on" } else { "off" };
            must("omarchy", &["device", "touchpad", mode])?;
        }
        ("top-up-once", 1 | 2) => {
            cmd_top_up(match args.get(1) {
                Some(v) => parse_bool(v, "top-up-once")?,
                None => !sys::top_up_note().exists(),
            })?;
        }
        ("ambient", 3) => {
            let on = parse_bool(&args[2], "ambient")?;
            let key = args[1].as_str();
            if !matches!(key, "auto_brightness" | "true_tone" | "eye_care") {
                return Err(format!("unknown ambient key: {key}"));
            }
            // True Tone, Eye Care and a manual warmth all set the same thing: one at a time.
            update_config(|c| {
                match key {
                    "auto_brightness" => c.auto_brightness = on,
                    "true_tone" => {
                        c.true_tone = on;
                        if on { c.eye_care = false; }
                    }
                    _ => {
                        c.eye_care = on;
                        if on { c.true_tone = false; }
                    }
                }
                if on && key != "auto_brightness" { c.manual_temp = 0; }
            })?;
            if !on && key != "auto_brightness" {
                ask_neutral();
            }
            wake()?;
        }
        ("charge-limit", 2) => {
            let pct = parse_i64(&args[1], "charge-limit")?;
            if !(40..=100).contains(&pct) {
                return Err(format!("charge-limit out of range: {pct} (expected 40..100)"));
            }
            cmd_charge_limit(pct)?;
        }
        ("gen-ir", 1) => {
            let dir = sys::share_dir();
            fir::generate_all(&dir).map_err(|e| format!("gen-ir failed: {e}"))?;
            println!("Wrote {} speaker calibration filters to {}", fir::CURVES.len(), dir.display());
        }
        _ => {
            return Err("Usage: redmi-ctrl [status [--fast]|perf|audio|audio-slot|audio-eq|audio-switch|audio-tone|audio-auto|audio-reset|audio-apply|volume|mute-toggle|mic-toggle|mic-volume|mic-source|ai-mic|call-clean|auto-ac|brightness|temp|display-hz|display-color|display-vrr|display-apply|stay-awake|touchpad|top-up-once|ambient|charge-limit|gen-ir]".into());
        }
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Err(e) = run_cli(&args) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_parsers_reject_nan_and_bad_values() {
        assert!(parse_finite_f64("NaN", "x").is_err());
        assert!(parse_finite_f64("inf", "x").is_err());
        assert!(parse_finite_f64("abc", "x").is_err());
        assert_eq!(parse_finite_f64("-2.5", "x").unwrap(), -2.5);
        assert!(parse_i64("80%", "limit").is_err());
        assert!(parse_bool("yes", "b").is_err());
        assert_eq!(parse_bool("1", "b").unwrap(), true);
        assert_eq!(parse_bool("off", "b").unwrap(), false);
    }
}
