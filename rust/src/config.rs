//! Persistent validated configuration and ambient state for REDMI Book Pro 16 2025.
use crate::dolby::{MODES, TONE_MODES};
use crate::json::{self, JsonBuilder};
use crate::sys;
use crate::tone::{EQ_MAX, TONES};
use std::fs;
use std::path::PathBuf;

/// A personal sound profile. As the DAX3 file has them: flat, everything on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    pub eq: [f64; 10],
    pub surround: bool,
    pub dialogue: bool,
    pub leveler: bool,
}

impl Default for Slot {
    fn default() -> Self {
        Self { eq: [0.0; 10], surround: true, dialogue: true, leveler: true }
    }
}

/// An equaliser setting on its half-dB step, if it is one.
pub fn eq_step(db: f64) -> Option<f64> {
    (db.abs() <= EQ_MAX).then(|| (db * 2.0).round() / 2.0 + 0.0) // + 0.0: no "-0"
}

#[derive(Debug, Clone)]
pub struct Config {
    pub audio_mode: String,
    /// The mode "audio on" goes back to.
    pub audio_last: String,
    /// Follow the app that plays (autoprofile.rs).
    pub audio_auto: bool,
    /// Personal profile in use: index in `slots`.
    pub audio_slot: usize,
    pub slots: [Slot; 3],
    /// Intelligent equaliser per mode, in the order of TONE_MODES.
    pub tones: [&'static str; TONE_MODES.len()],
    pub ai_mic: bool,
    /// Noise removal for the voices heard in calls (callclean.rs).
    pub call_clean: bool,
    /// Charge limit in per cent; 0 = never chosen here.
    pub charge_limit: i64,
    pub auto_ac_profile: bool,
    pub ac_hz: i64,
    pub ac_perf: String,
    pub display_hz: i64,
    pub display_scale: f64,
    pub display_color: String,
    pub display_vrr: i64,
    pub auto_brightness: bool,
    pub true_tone: bool,
    pub eye_care: bool,
    pub manual_temp: i64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            audio_mode: "dynamic".into(),
            audio_last: "dynamic".into(),
            audio_auto: false,
            audio_slot: 0,
            slots: [Slot::default(); 3],
            tones: TONE_MODES.map(|(_, _, tone)| tone),
            ai_mic: false,
            call_clean: false,
            charge_limit: 0,
            auto_ac_profile: true,
            ac_hz: 165,
            ac_perf: "smart".into(),
            display_hz: 165,
            display_scale: 2.0,
            display_color: "vivid".into(),
            display_vrr: 0,
            auto_brightness: false,
            true_tone: false,
            eye_care: false,
            manual_temp: 0,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        sys::state_dir().join("config.json")
    }

    fn backup_path() -> PathBuf {
        sys::state_dir().join("config.json.bak")
    }

    pub fn load() -> Self {
        let mut c = Self::default();
        // A damaged file must not reset everything: fall back to the last good one.
        let Some(j) = [Self::path(), Self::backup_path()]
            .iter()
            .find_map(|p| json::parse(&fs::read_to_string(p).ok()?))
        else {
            return c;
        };
        if let Some(v) = j.get("audio_mode").and_then(|v| v.as_str()) {
            if MODES.contains(&v) {
                c.audio_mode = v.into();
                if v != "off" {
                    c.audio_last = v.into(); // for files from before audio_last
                }
            }
        }
        if let Some(v) = j.get("audio_last").and_then(|v| v.as_str()) {
            if MODES.contains(&v) && v != "off" {
                c.audio_last = v.into();
            }
        }
        if let Some(v) = j.get("audio_auto").and_then(|v| v.as_bool()) {
            c.audio_auto = v;
        }
        if let Some(v) = j.get("audio_slot").and_then(|v| v.as_i64()) {
            if (1..=3).contains(&v) {
                c.audio_slot = v as usize - 1;
            }
        }
        for (i, slot) in c.slots.iter_mut().enumerate() {
            let list = |k: &str| j.get(k).and_then(|v| v.as_arr());
            let eq = list(&format!("audio_eq{}", i + 1)).unwrap_or_default();
            for (to, v) in slot.eq.iter_mut().zip(eq) {
                *to = v.as_f64().and_then(eq_step).unwrap_or(0.0);
            }
            for (key, to) in [
                ("audio_surround", &mut slot.surround),
                ("audio_dialogue", &mut slot.dialogue),
                ("audio_leveler", &mut slot.leveler),
            ] {
                if let Some(v) = list(key).and_then(|l| l.get(i)?.as_bool()) {
                    *to = v;
                }
            }
        }
        for ((mode, ..), to) in TONE_MODES.iter().zip(c.tones.iter_mut()) {
            let saved = j.get(&format!("audio_tone_{mode}")).and_then(|v| v.as_str());
            if let Some(t) = TONES.iter().find(|t| Some(**t) == saved) {
                *to = t;
            }
        }
        if let Some(v) = j.get("ai_mic").and_then(|v| v.as_bool()) {
            c.ai_mic = v;
        }
        if let Some(v) = j.get("call_clean").and_then(|v| v.as_bool()) {
            c.call_clean = v;
        }
        if let Some(v) = j.get("auto_ac_profile").and_then(|v| v.as_bool()) {
            c.auto_ac_profile = v;
        }
        if let Some(v) = j.get("ac_hz").and_then(|v| v.as_i64()) {
            if matches!(v, 120 | 165) {
                c.ac_hz = v;
            }
        }
        if let Some(v) = j.get("ac_perf").and_then(|v| v.as_str()) {
            if matches!(v, "quiet" | "smart" | "turbo" | "extreme") {
                c.ac_perf = v.into();
            }
        }
        if let Some(v) = j.get("charge_limit").and_then(|v| v.as_i64()) {
            if v == 0 || (40..=100).contains(&v) {
                c.charge_limit = v;
            }
        }
        if let Some(v) = j.get("display_hz").and_then(|v| v.as_i64()) {
            if matches!(v, 120 | 165) {
                c.display_hz = v;
            }
        }
        if let Some(v) = j.get("display_scale").and_then(|v| v.as_f64()) {
            if v.is_finite() && (1.0..=3.0).contains(&v) {
                c.display_scale = (v * 100.0).round() / 100.0;
            }
        }
        if let Some(v) = j.get("display_color").and_then(|v| v.as_str()) {
            c.display_color = match v {
                "edid" => "edid".into(),
                "vivid" | "dcip3" => "vivid".into(),
                _ => c.display_color,
            };
        }
        if let Some(v) = j.get("display_vrr").and_then(|v| v.as_i64()) {
            if matches!(v, 0 | 1 | 2) {
                c.display_vrr = v;
            }
        }
        if let Some(v) = j.get("auto_brightness").and_then(|v| v.as_bool()) {
            c.auto_brightness = v;
        }
        if let Some(v) = j.get("true_tone").and_then(|v| v.as_bool()) {
            c.true_tone = v;
        }
        if let Some(v) = j.get("eye_care").and_then(|v| v.as_bool()) {
            c.eye_care = v;
        }
        if let Some(v) = j.get("manual_temp").and_then(|v| v.as_i64()) {
            c.manual_temp = if v == 0 { 0 } else { v.clamp(3000, 6400) };
        }
        c
    }

    /// Held while the settings are read and changed.
    pub fn lock() -> std::io::Result<fs::File> {
        let dir = sys::state_dir();
        fs::create_dir_all(&dir)?;
        let lock = fs::File::create(dir.join(".config.lock"))?;
        lock.lock()?;
        Ok(lock)
    }

    /// Read, change and save as one step under a lock, so the panel and the
    /// background service can never undo each other's changes.
    pub fn update(change: impl FnOnce(&mut Self)) -> std::io::Result<Self> {
        let _lock = Self::lock()?;
        let mut c = Self::load();
        change(&mut c);
        c.save()?;
        Ok(c)
    }

    fn save(&self) -> std::io::Result<()> {
        let mut b = JsonBuilder::new();
        b.str("audio_mode", &self.audio_mode)
            .str("audio_last", &self.audio_last)
            .bool("audio_auto", self.audio_auto)
            .i64("audio_slot", self.audio_slot as i64 + 1)
            .bool("ai_mic", self.ai_mic)
            .bool("call_clean", self.call_clean)
            .i64("charge_limit", self.charge_limit)
            .bool("auto_ac_profile", self.auto_ac_profile)
            .i64("ac_hz", self.ac_hz)
            .str("ac_perf", &self.ac_perf)
            .i64("display_hz", self.display_hz)
            .f64("display_scale", self.display_scale)
            .str("display_color", &self.display_color)
            .i64("display_vrr", self.display_vrr)
            .bool("auto_brightness", self.auto_brightness)
            .bool("true_tone", self.true_tone)
            .bool("eye_care", self.eye_care)
            .i64("manual_temp", self.manual_temp)
            .list("audio_surround", self.slots.map(|s| s.surround))
            .list("audio_dialogue", self.slots.map(|s| s.dialogue))
            .list("audio_leveler", self.slots.map(|s| s.leveler));
        for (i, slot) in self.slots.iter().enumerate() {
            b.list(&format!("audio_eq{}", i + 1), slot.eq);
        }
        for ((mode, ..), tone) in TONE_MODES.iter().zip(self.tones) {
            b.str(&format!("audio_tone_{mode}"), tone);
        }
        let txt = b.finish();
        sys::wr_atomic_str(Self::path(), &txt)?;
        sys::wr_atomic_str(Self::backup_path(), &txt)
    }
}

#[derive(Debug, Default)]
pub struct AmbientTelemetry {
    pub lux: Option<f64>,
    pub kelvin: Option<i64>,
    pub applied_k: Option<i64>,
    pub has_sensor: bool,
}

impl AmbientTelemetry {
    pub fn path() -> PathBuf {
        sys::state_dir().join("ambient.json")
    }

    pub fn load() -> Self {
        let mut a = Self {
            has_sensor: true,
            ..Default::default()
        };
        let Ok(txt) = fs::read_to_string(Self::path()) else {
            return a;
        };
        let Some(j) = json::parse(&txt) else {
            return a;
        };
        a.lux = j.get("lux").and_then(|v| v.as_f64());
        a.kelvin = j.get("kelvin").and_then(|v| v.as_i64());
        a.applied_k = j.get("applied_k").and_then(|v| v.as_i64());
        if let Some(h) = j.get("has_sensor").and_then(|v| v.as_bool()) {
            a.has_sensor = h;
        }
        a
    }
}
