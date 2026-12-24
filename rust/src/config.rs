//! Persistent validated configuration and ambient state for REDMI Book Pro 16 2025.
use crate::json::{self, JsonBuilder};
use crate::sys;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub audio_mode: String,
    pub bass_db: f64,
    pub treble_db: f64,
    pub loudness: String,
    pub ai_mic: bool,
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
            bass_db: 0.0,
            treble_db: 0.0,
            loudness: "normal".into(),
            ai_mic: false,
            auto_ac_profile: true,
            ac_hz: 165,
            ac_perf: "balanced".into(),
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

    pub fn load() -> Self {
        let mut c = Self::default();
        let Ok(txt) = fs::read_to_string(Self::path()) else {
            return c;
        };
        let Some(j) = json::parse(&txt) else {
            return c;
        };
        if let Some(v) = j.get("audio_mode").and_then(|v| v.as_str()) {
            if matches!(v, "dynamic" | "music" | "movie" | "voice" | "off") {
                c.audio_mode = v.into();
            }
        }
        if let Some(v) = j.get("bass_db").and_then(|v| v.as_f64()) {
            c.bass_db = (v.clamp(-4.0, 4.0) * 10.0).round() / 10.0;
        }
        if let Some(v) = j.get("treble_db").and_then(|v| v.as_f64()) {
            c.treble_db = (v.clamp(-4.0, 4.0) * 10.0).round() / 10.0;
        }
        if let Some(v) = j.get("loudness").and_then(|v| v.as_str()) {
            if matches!(v, "low" | "normal" | "max") {
                c.loudness = v.into();
            }
        }
        if let Some(v) = j.get("ai_mic").and_then(|v| v.as_bool()) {
            c.ai_mic = v;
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
            if matches!(v, "balanced" | "turbo" | "extreme") {
                c.ac_perf = v.into();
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

    pub fn save(&self) -> std::io::Result<()> {
        let mut b = JsonBuilder::new();
        b.str("audio_mode", &self.audio_mode)
            .f64("bass_db", self.bass_db)
            .f64("treble_db", self.treble_db)
            .str("loudness", &self.loudness)
            .bool("ai_mic", self.ai_mic)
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
            .i64("manual_temp", self.manual_temp);
        sys::wr_atomic_str(Self::path(), &b.finish())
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
