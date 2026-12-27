//! Speaker sound modes: Xiaomi's Dolby DAX3 tuning for this laptop (1D72:2409) as one
//! PipeWire filter graph. Every filter in it is fixed and a mode is a set of faders, so
//! switching neither restarts nor clicks (changing a filter live clicks). Names and
//! numbers follow the DAX3 file (1/16 dB there, dB here); the constants the file does not
//! give are marked as ours.
use crate::autoprofile;
use crate::config::Config;
use crate::fir::{self, CURVES, FREQS};
use crate::sys::{self, SPEAKER_SINK};
use crate::tone::{self, Tone};
use std::f64::consts::PI;
use std::fs;
use std::process::{Command, Stdio};

pub const MODES: [&str; 8] =
    ["dynamic", "movie", "music", "game", "voice", "course", "personal", "off"];

/// The modes where the user picks the intelligent equaliser: name, ieq-amount, default. In
/// dynamic it follows the content by itself (mi-ieq-steering) and the app shows no choice.
pub const TONE_MODES: [(&str, f64, &str); 5] = [
    ("movie", 10.0, "off"),
    ("music", 4.0, "balanced"),
    ("game", 10.0, "off"),
    ("voice", 10.0, "off"),
    ("course", 10.0, "off"),
];

/// The node the volume keys, the panel and WirePlumber see as the built-in speakers.
pub const TUNING_SINK: &str = "redmi_dolby_speaker";
/// The stream that plays the tuned sound on the speakers.
pub const TUNING_OUT: &str = "redmi_speaker_tuning_out";

/// regulator-tuning threshold_high of the isolated bands, dB. The two lowest (47 and
/// 141 Hz) share one band here and the stricter limit: 47 Hz alone is allowed 1 to 3 dB
/// more, which these speakers cannot play anyway. The file has none of them for voice,
/// where the curve does not lift the bass; they stay on there too, for music played in it.
const REG_LIMITS: [f64; 6] = [-10.0, -12.0, -15.0, -13.0, -9.0, -12.0];
/// How far a loud tone gets past its threshold in the LSP bands (measured), taken off
/// up front so that Xiaomi's limits hold.
const REG_LEAK: [f64; 6] = [1.9, 1.9, 3.0, 2.6, 0.5, 5.0];
/// Halfway between the DAX3 band centres. The last edge sits a little higher, or the
/// unlimited top band would let 844 Hz through.
const REG_EDGES: [f64; 6] = [188.0, 281.0, 398.0, 562.0, 750.0, 1060.0];
/// Each band listens this much wider than it cuts. Otherwise a tone near an edge is
/// only half limited.
const REG_LISTEN: f64 = 1.35;

/// volume-leveler target: -320/16.
const LEVEL_TARGET: f64 = -20.0;
/// Below this the leveler lifts no further (ours): it adds at most 6 dB, or a sudden loud
/// sound after silence would jump out before the leveler is back down.
const LEVEL_FLOOR: f64 = -40.0;
/// The leveler itself runs at the most any mode asks for (movie, 5 of 16); the others mix
/// in less of it.
const LEVEL_FULL: f64 = 5.0 / 16.0;
/// Loudness (RMS) where the volmax boost starts to give way (ours, from loopback
/// captures of DAX3 on Windows). It hands the boost back slowly, so that the limiter
/// is not held down all the time.
const VOLMAX_KNEE: f64 = -12.0;
const VOLMAX_RATIO: f64 = 4.0;

/// Faders close in on their value like a capacitor; a mode change takes a quarter second.
const FADER_S: f64 = 0.08;
/// The volume follows its key faster.
const VOLUME_S: f64 = 0.015;
/// Where the ones that open and shut a path head. Past the ends, so that they get all the
/// way to exactly 0 or 1.
const FADER_OPEN: f64 = 1.05;
const FADER_SHUT: f64 = -0.05;

/// The LSP plugins draw graphs nobody sees here; without them they cost less.
const NO_GRAPHS: &str = r#""pause" = 1 "igv_l" = 0 "igv_r" = 0 "ogv_l" = 0 "ogv_r" = 0 "scgv_l" = 0 "scgv_r" = 0 "grgv_l" = 0 "grgv_r" = 0"#;
const NO_COMP_GRAPHS: &str = r#""pause" = 1 "ilv_l" = 0 "ilv_r" = 0 "olv_l" = 0 "olv_r" = 0 "slv_l" = 0 "slv_r" = 0 "elv_l" = 0 "elv_r" = 0"#;
const NO_BAND_GRAPHS: &str = r#""ife_l" = 0 "ife_r" = 0 "ofe_l" = 0 "ofe_r" = 0"#;

const RATE: f64 = 48000.0;
/// Look-ahead of the final limiter, and the delay of the untouched path beside it.
const LOOKAHEAD_MS: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    /// False = untouched sound; the rest waits behind the closed output.
    on: bool,
    /// Calibration curve: index in fir::CURVES.
    curve: usize,
    /// Dialogue lift in the centre. DAX3 does this only while it hears speech; without
    /// that detection the lift is kept small.
    speech_db: f64,
    /// Lift of the difference between left and right above the bass.
    side_db: f64,
    /// Share of every loudness difference taken away: volume-leveler-amount / 16.
    leveler: f64,
    volmax_db: f64,
    tone: Tone,
}

#[derive(Clone, Copy)]
enum Kind {
    HighShelf,
    Bell,
}

/// A fixed filter that a fader mixes in: at 1 it lifts by `db`, in between by less.
struct Shape {
    name: &'static str,
    kind: Kind,
    hz: f64,
    q: f64,
    db: f64,
}

/// On the centre: presence, where DAX3 was measured to lift speech.
const SPEECH: Shape = Shape { name: "speech", kind: Kind::Bell, hz: 2800.0, q: 0.6, db: 2.0 };
/// On the sides: everything but the bass.
const WIDE: Shape = Shape { name: "wide", kind: Kind::HighShelf, hz: 600.0, q: 0.707, db: 3.0 };

impl Shape {
    /// How far to open the fader for a lift of `db`.
    fn share(&self, db: f64) -> f64 {
        (lin(db) - 1.0) / (lin(self.db) - 1.0)
    }

    /// What the filter adds to the sound, without the sound itself (RBJ cookbook, minus 1).
    fn coefficients(&self) -> String {
        let a = 10f64.powf(self.db / 40.0);
        let w = 2.0 * PI * self.hz / RATE;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * self.q);
        let (b, a) = match self.kind {
            Kind::Bell => (
                [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
                [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
            ),
            Kind::HighShelf => {
                let (p, m, s) = (a + 1.0, a - 1.0, 2.0 * a.sqrt() * alpha);
                (
                    [a * (p + m * cos + s), -2.0 * a * (m + p * cos), a * (p + m * cos - s)],
                    [p - m * cos + s, 2.0 * (m - p * cos), p - m * cos - s],
                )
            }
        };
        raw([b[0] - a[0], b[1] - a[1], b[2] - a[2]], a)
    }
}

fn raw(b: [f64; 3], a: [f64; 3]) -> String {
    format!(
        "coefficients = [ {{ rate = {RATE} b0 = {:.9} b1 = {:.9} b2 = {:.9} a0 = 1.0 a1 = {:.9} a2 = {:.9} }} ]",
        b[0] / a[0],
        b[1] / a[0],
        b[2] / a[0],
        a[1] / a[0],
        a[2] / a[0]
    )
}

fn base_profile(mode: &str) -> Option<Profile> {
    let p = Profile {
        on: true,
        curve: fir::MAIN,
        speech_db: 0.0,
        side_db: 0.0,
        leveler: 0.0,
        volmax_db: 6.0,
        tone: Tone::FLAT,
    };
    Some(match mode {
        "dynamic" => Profile {
            tone: Tone::ieq("balanced", 5.0),
            speech_db: 1.0,
            side_db: 0.5,
            leveler: 4.0 / 16.0,
            volmax_db: 5.0,
            ..p
        },
        "movie" => Profile { speech_db: 1.0, side_db: 3.0, leveler: 5.0 / 16.0, ..p },
        "music" => Profile { volmax_db: 5.0, ..p },
        "game" => p,
        "voice" => Profile { curve: fir::VOICE, speech_db: 1.6, ..p },
        "course" => Profile { speech_db: 1.0, volmax_db: 4.0, ..p },
        "personal" => Profile { speech_db: 2.0, side_db: 1.5, leveler: 3.0 / 16.0, ..p },
        "off" => Profile { on: false, ..p },
        _ => return None,
    })
}

/// The mode the speakers play in: the automatic pick (autoprofile.rs) or the user's own.
pub fn playing_mode(cfg: &Config) -> String {
    let auto = (cfg.audio_auto && cfg.audio_mode != "off").then(autoprofile::picked).flatten();
    auto.map_or_else(|| cfg.audio_mode.clone(), String::from)
}

/// The intelligent equaliser of a mode, None where there is no choice.
pub fn tone_of(cfg: &Config, mode: &str) -> Option<&'static str> {
    TONE_MODES.iter().position(|(m, ..)| *m == mode).map(|i| cfg.tones[i])
}

fn profile(cfg: &Config, mode: &str) -> Profile {
    let mut p = base_profile(mode).unwrap_or_else(|| base_profile("dynamic").unwrap());
    if let Some((m, amount, _)) = TONE_MODES.iter().find(|(m, ..)| *m == mode) {
        p.tone = Tone::ieq(tone_of(cfg, m).unwrap_or("off"), *amount);
    }
    if mode == "music" {
        // The file adds a 2:1 compressor above -2 and -4 dB. The volmax stage already holds
        // the sound below that, so only its makeup is left: 1 dB, and 2 dB above 1500 Hz.
        // It counts as part of the 6 dB of volmax.
        for (v, f) in p.tone.fixed.iter_mut().zip(FREQS) {
            *v += if f < 1500.0 { 1.0 } else { 2.0 };
        }
    }
    if mode == "personal" {
        let slot = &cfg.slots[cfg.audio_slot];
        p.tone.eq = slot.eq;
        p.speech_db *= f64::from(slot.dialogue);
        p.side_db *= f64::from(slot.surround);
        p.leveler *= f64::from(slot.leveler);
    }
    p
}

/// The tone the mode in use gives the speakers, dB at the band centres of the file.
pub fn curve(cfg: &Config) -> [f64; 20] {
    let p = profile(cfg, &playing_mode(cfg));
    if !p.on {
        return [0.0; 20];
    }
    std::array::from_fn(|i| CURVES[p.curve].1[i] + p.tone.db(FREQS[i]))
}

fn lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Every value that differs between modes: fader, where it heads.
fn faders(p: &Profile) -> Vec<(String, f64)> {
    let path = |open: bool| if open { FADER_OPEN } else { FADER_SHUT };
    let mut f: Vec<(String, f64)> =
        CURVES.iter().enumerate().map(|(i, (n, _))| (n.to_string(), path(p.curve == i))).collect();
    let mut add = |name: &str, v: f64| f.push((name.to_string(), v));
    add("wet", path(p.on));
    add("level", p.leveler / LEVEL_FULL);
    add(SPEECH.name, SPEECH.share(p.speech_db));
    add(WIDE.name, WIDE.share(p.side_db));
    // The leveler and the volmax stage only take away. What they may add is one fixed
    // gain in front of the volmax stage.
    add("boost", lin(p.volmax_db + p.leveler * (LEVEL_TARGET - LEVEL_FLOOR)));
    for (i, v) in tone::amounts(&p.tone).iter().enumerate() {
        add(&format!("tone{i}"), *v);
    }
    f
}

fn esc(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\n' | '\r'))
        .flat_map(|c| matches!(c, '\\' | '"').then_some('\\').into_iter().chain([c]))
        .collect()
}

fn graph(p: &Profile) -> String {
    let share = sys::share_dir();
    let mut nodes = String::new();
    let mut links = String::new();

    let mut node = |kind: &str, name: &str, config: &str, control: &str| {
        let kind = match kind.strip_prefix("lsp ") {
            Some(plug) => {
                format!("type = lv2 plugin = \"http://lsp-plug.in/plugins/lv2/{plug}\"")
            }
            None => format!("type = builtin label = {kind}"),
        };
        let config =
            if config.is_empty() { String::new() } else { format!(" config = {{ {config} }}") };
        nodes.push_str(&format!(
            "                    {{ {kind} name = {name}{config} control = {{ {control} }} }}\n"
        ));
    };
    let mut link = |from: &str, to: &str| {
        links.push_str(&format!(
            "                    {{ output = \"{from}\" input = \"{to}\" }}\n"
        ));
    };

    for ch in ["l", "r"] {
        node("copy", &format!("in_{ch}"), "", "");
    }
    // Faders: a constant, smoothed. PipeWire's own "ramp" cannot be set (in 1.6 its controls
    // stay at 0), and a plain gain moves in audible steps, once per block.
    let k = 1.0 / (FADER_S * RATE);
    let smooth = raw([k, 0.0, 0.0], [1.0, k - 1.0, 0.0]);
    // PipeWire has room for 32 links straight from the input and checks nothing, so the
    // faders hang on a node of their own.
    node("linear", "zero", "", r#""Mult" = 0.0 "Add" = 0.0"#);
    link("in_l:Out", "zero:In");
    for (name, v) in faders(p) {
        node("linear", &format!("fade_{name}"), "", &format!(r#""Mult" = 0.0 "Add" = {v:.6}"#));
        node("bq_raw", &format!("smooth_{name}"), &smooth, "");
        link("zero:Out", &format!("fade_{name}:In"));
        link(&format!("fade_{name}:Out"), &format!("smooth_{name}:In"));
        if !name.starts_with("tone") {
            let max = if name == "boost" { 10.0 } else { 1.0 };
            node("clamp", &format!("gain_{name}"), "", &format!(r#""Min" = 0.0 "Max" = {max:.1}"#));
            link(&format!("smooth_{name}:Out"), &format!("gain_{name}:In"));
        }
    }
    for (rest, of) in [("dry", "wet"), ("flat", "level")] {
        node("linear", &format!("gain_{rest}"), "", r#""Mult" = -1.0 "Add" = 1.0"#);
        link(&format!("gain_{of}:Out"), &format!("gain_{rest}:In"));
    }
    // The volume of the sink (capture.volumes) as a signal, for the tuned and the
    // untouched path alike. Smoothed, or each press of a volume key ticks. It aims a
    // thousandth of a dB high, so that full volume ends at exactly 1.
    let k = 1.0 / (VOLUME_S * RATE);
    let smooth = raw([k * 1.0001, 0.0, 0.0], [1.0, k - 1.0, 0.0]);
    for ch in ["l", "r"] {
        node("linear", &format!("volume_{ch}"), "", r#""Mult" = 0.0 "Add" = 1.0"#);
        node("bq_raw", &format!("volsmooth_{ch}"), &smooth, "");
        node("clamp", &format!("vol_{ch}"), "", r#""Min" = 0.0 "Max" = 1.0"#);
        link(&format!("in_{ch}:Out"), &format!("volume_{ch}:In"));
        link(&format!("volume_{ch}:Out"), &format!("volsmooth_{ch}:In"));
        link(&format!("volsmooth_{ch}:Out"), &format!("vol_{ch}:In"));
    }
    // Leveler: levels the programme, so it comes before the volume. All sidechains below
    // take the louder of left and right, and cut both alike: the image stays put.
    node(
        "lsp compressor_stereo",
        "lev",
        "",
        &format!(
            r#"{NO_COMP_GRAPHS} "scs" = 5 "scm" = 1 "scr" = 200.0 "at" = 150.0 "rt" = 2000.0 "kn" = 0.5 "al" = {:.5} "cr" = {:.5}"#,
            lin(LEVEL_FLOOR),
            1.0 / (1.0 - LEVEL_FULL)
        ),
    );
    for ch in ["l", "r"] {
        link(&format!("in_{ch}:Out"), &format!("lev:in_{ch}"));
        node("mixer", &format!("level_{ch}"), "", "");
        for (i, (path, from)) in
            [("level", format!("lev:out_{ch}")), ("flat", format!("in_{ch}:Out"))].iter().enumerate()
        {
            let part = format!("{path}part_{ch}");
            node("mult", &part, "", "");
            link(from, &format!("{part}:In 1"));
            link(&format!("gain_{path}:Out"), &format!("{part}:In 2"));
            link(&format!("vol_{ch}:Out"), &format!("{part}:In 3"));
            link(&format!("{part}:Out"), &format!("level_{ch}:In {}", i + 1));
        }

        node("mixer", &format!("cal_{ch}"), "", "");
        for (i, (name, _)) in CURVES.iter().enumerate() {
            let file = esc(&share.join(fir::file_name(name)).to_string_lossy());
            let conv = format!("eq_{name}_{ch}");
            node("convolver", &conv, &format!("filename = \"{file}\" channel = 0"), "");
            link(&format!("level_{ch}:Out"), &format!("{conv}:In"));
            let cut = format!("cut_{name}_{ch}");
            node("mult", &cut, "", "");
            link(&format!("{conv}:Out"), &format!("{cut}:In 1"));
            link(&format!("gain_{name}:Out"), &format!("{cut}:In 2"));
            link(&format!("{cut}:Out"), &format!("cal_{ch}:In {}", i + 1));
        }
        // The tone bank (tone.rs): the sound plus a share of every fixed filter. A mixer
        // and a param_eq take eight; one param_eq costs far less than eight filters.
        node("mixer", &format!("tone_{ch}"), "", "");
        link(&format!("cal_{ch}:Out"), &format!("tone_{ch}:In 1"));
        let bank: Vec<_> = tone::sections().collect();
        for (n, eight) in bank.chunks(8).enumerate() {
            let filters: Vec<String> = eight
                .iter()
                .enumerate()
                .map(|(i, (shape, hz))| {
                    format!("filters{} = [ {{ type = {shape} freq = {hz:.6} q = {:.1} }} ]", i + 1, tone::Q)
                })
                .collect();
            node("param_eq", &format!("bank{n}_{ch}"), &filters.join(" "), "");
            for i in 1..=eight.len() {
                link(&format!("cal_{ch}:Out"), &format!("bank{n}_{ch}:In {i}"));
            }
        }
        for i in 0..tone::PARTS {
            let from = match i.checked_sub(1) {
                None => format!("cal_{ch}:Out"),
                Some(f) => format!("bank{}_{ch}:Out {}", f / 8, f % 8 + 1),
            };
            let (part, sum) = (format!("part{i}_{ch}"), format!("sum{}_{ch}", i / 8));
            node("mult", &part, "", "");
            link(&from, &format!("{part}:In 1"));
            link(&format!("smooth_tone{i}:Out"), &format!("{part}:In 2"));
            if i % 8 == 0 {
                node("mixer", &sum, "", "");
                link(&format!("{sum}:Out"), &format!("tone_{ch}:In {}", i / 8 + 2));
            }
            link(&format!("{part}:Out"), &format!("{sum}:In {}", i % 8 + 1));
        }
    }

    // Centre and sides apart: dialogue sits in the centre, width in the sides.
    node("invert", "neg_r", "", "");
    link("tone_r:Out", "neg_r:In");
    for (name, right, shape) in [("mid", "tone_r", &SPEECH), ("side", "neg_r", &WIDE)] {
        node("mixer", name, "", r#""Gain 1" = 0.5 "Gain 2" = 0.5"#);
        link("tone_l:Out", &format!("{name}:In 1"));
        link(&format!("{right}:Out"), &format!("{name}:In 2"));
        let (f, part, sum) = (shape.name, format!("{}part", shape.name), format!("{name}_sum"));
        node("bq_raw", f, &shape.coefficients(), "");
        node("mult", &part, "", "");
        node("mixer", &sum, "", "");
        link(&format!("{name}:Out"), &format!("{f}:In"));
        link(&format!("{f}:Out"), &format!("{part}:In 1"));
        link(&format!("gain_{f}:Out"), &format!("{part}:In 2"));
        link(&format!("{name}:Out"), &format!("{sum}:In 1"));
        link(&format!("{part}:Out"), &format!("{sum}:In 2"));
    }
    node("invert", "neg_s", "", "");
    link("side_sum:Out", "neg_s:In");
    for (ch, side) in [("l", "side_sum"), ("r", "neg_s")] {
        node("mixer", &format!("ms_{ch}"), "", "");
        link("mid_sum:Out", &format!("ms_{ch}:In 1"));
        link(&format!("{side}:Out"), &format!("ms_{ch}:In 2"));
    }

    node(
        "lsp compressor_stereo",
        "vmx",
        "",
        &format!(
            r#"{NO_COMP_GRAPHS} "scs" = 5 "scm" = 1 "scr" = 100.0 "at" = 60.0 "rt" = 800.0 "kn" = 0.5 "cr" = {VOLMAX_RATIO} "al" = {:.5}"#,
            lin(VOLMAX_KNEE)
        ),
    );
    let mut reg = format!(r#"{NO_BAND_GRAPHS} "mode" = 0 "slope" = 5 "envb" = 0 "ce_6" = 0 "cbe_7" = 0"#);
    for b in 0..REG_LIMITS.len() {
        if b > 0 {
            reg.push_str(&format!(
                r#" "sclc_{b}" = 1 "sclf_{b}" = {:.1}"#,
                REG_EDGES[b - 1] / REG_LISTEN
            ));
        }
        reg.push_str(&format!(
            r#" "cbe_{n}" = 1 "sf_{n}" = {edge:.1} "schc_{b}" = 1 "schf_{b}" = {hi:.1} "scs_{b}" = 5 "scm_{b}" = 0 "al_{b}" = {al:.5} "cr_{b}" = 100.0 "kn_{b}" = 0.5 "at_{b}" = 20.0 "rt_{b}" = 100.0"#,
            n = b + 1,
            edge = REG_EDGES[b],
            al = lin(REG_LIMITS[b] - REG_LEAK[b]),
            hi = REG_EDGES[b] * REG_LISTEN,
        ));
    }
    node("lsp mb_compressor_stereo", "reg", "", &reg);
    // "boost" would lift everything by the ceiling again.
    node(
        "lsp limiter_stereo",
        "lim",
        "",
        &format!(
            r#"{NO_GRAPHS} "th" = 0.89125 "boost" = 0 "lk" = {LOOKAHEAD_MS} "at" = 2.5 "rt" = 10.0 "alr" = 1 "alr_at" = 10.0 "alr_rt" = 200.0 "knee" = 2.0"#
        ),
    );
    for ch in ["l", "r"] {
        node("mult", &format!("boost_{ch}"), "", "");
        link(&format!("ms_{ch}:Out"), &format!("boost_{ch}:In 1"));
        link("gain_boost:Out", &format!("boost_{ch}:In 2"));
        link(&format!("boost_{ch}:Out"), &format!("vmx:in_{ch}"));
        for (a, b) in [("vmx", "reg"), ("reg", "lim")] {
            link(&format!("{a}:out_{ch}"), &format!("{b}:in_{ch}"));
        }
        // Mode "off": nothing but the volume, delayed as much as the limiter does.
        node(
            "delay",
            &format!("late_{ch}"),
            "\"max-delay\" = 0.02",
            &format!(r#""Delay (s)" = {}"#, LOOKAHEAD_MS / 1000.0),
        );
        node("mult", &format!("bare_{ch}"), "", "");
        link(&format!("in_{ch}:Out"), &format!("bare_{ch}:In 1"));
        link(&format!("vol_{ch}:Out"), &format!("bare_{ch}:In 2"));
        link(&format!("bare_{ch}:Out"), &format!("late_{ch}:In"));
        node("mixer", &format!("out_{ch}"), "", "");
        for (i, (path, from)) in
            [("wet", format!("lim:out_{ch}")), ("dry", format!("late_{ch}:Out"))].iter().enumerate()
        {
            node("mult", &format!("{path}_{ch}"), "", "");
            link(from, &format!("{path}_{ch}:In 1"));
            link(&format!("gain_{path}:Out"), &format!("{path}_{ch}:In 2"));
            link(&format!("{path}_{ch}:Out"), &format!("out_{ch}:In {}", i + 1));
        }
    }

    format!(
        r#"                nodes = [
{nodes}                ]
                links = [
{links}                ]
                inputs  = [ "in_l:In" "in_r:In" ]
                outputs = [ "out_l:Out" "out_r:Out" ]
                capture.volumes = [ {{ control = "volume_l:Add" }} {{ control = "volume_r:Add" }} ]
"#
    )
}

fn conf(cfg: &Config) -> String {
    let mode = playing_mode(cfg);
    format!(
        r#"# Written by redmi-ctrl (mode={mode}).
# Xiaomi's Dolby DAX3 speaker tuning for REDMI Book Pro 16 2025 (1d72:2409).

context.properties = {{
    log.level = 0
}}

context.spa-libs = {{
    audio.convert.* = audioconvert/libspa-audioconvert
    support.*       = support/libspa-support
}}

context.modules = [
    {{ name = libpipewire-module-rt
        flags = [ ifexists nofail ]
    }}
    {{ name = libpipewire-module-protocol-native }}
    {{ name = libpipewire-module-client-node }}
    {{ name = libpipewire-module-adapter }}
    {{ name = libpipewire-module-filter-chain
        args = {{
            node.description = "REDMI Book Dolby Speakers"
            media.name       = "REDMI Book Dolby Speakers"
            filter.graph = {{
{graph}            }}
            capture.props = {{
                node.name        = "{TUNING_SINK}"
                # Must stay a normal sink: Chrome gets no sound through an Internal one.
                media.class      = Audio/Sink
                audio.channels   = 2
                audio.position   = [ FL FR ]
                audio.rate       = 48000
                priority.session = 1015
                priority.driver  = 1015
                device.icon-name = "audio-speakers"
                # Part of the built-in speakers, not an output of its own: WirePlumber
                # puts it in front of this one sink, and never of HDMI/Bluetooth.
                filter.smart        = true
                filter.smart.name   = "redmi-dolby"
                filter.smart.target = {{ node.name = "{SPEAKER_SINK}" }}
            }}
            playback.props = {{
                # Not named after the sink: Omarchy's volume keys would then look through
                # the tuning and move the speakers, where the volume must stay at 100 %.
                node.name        = "{TUNING_OUT}"
                node.passive     = true
                # No speakers (headphones in): wait, never move to another output.
                node.dont-fallback = true
                node.linger      = true
                audio.channels   = 2
                audio.position   = [ FL FR ]
                audio.rate       = 48000
                target.object    = "{SPEAKER_SINK}"
            }}
        }}
    }}
]
"#,
        graph = graph(&profile(cfg, &mode)),
    )
}

/// Bring the running tuning to the saved settings, without a gap in the sound. False if it
/// is not running or is an older graph: then it has to be restarted.
///
/// Callers hold `lock()`. The settings are read here, so whoever comes last applies
/// everything saved by then, and nobody applies something older on top of it.
pub fn apply() -> std::io::Result<bool> {
    let cfg = Config::load();
    if CURVES.iter().any(|(n, _)| !sys::share_dir().join(fir::file_name(n)).exists()) {
        fir::generate_all(&sys::share_dir())?;
    }
    let path = sys::cfg_dir().join("dolby-pipewire.conf");
    let mut conf = conf(&cfg);
    let id = find_node();
    // The file is written after the fade, so when it says the same, so does the sound.
    // While a slider is dragged, one of several waiting calls does the work for all.
    if id.is_some() && fs::read_to_string(&path).is_ok_and(|old| old == conf) {
        return Ok(true);
    }
    let live = id.is_some_and(|id| set_live(&id, &profile(&cfg, &playing_mode(&cfg))));
    if !live {
        conf.push_str("# Not heard yet: needs a restart.\n"); // so the next call tries again
    }
    sys::wr_atomic_str(path, &conf)?;
    Ok(live)
}

/// None while someone else changes it.
pub fn try_lock() -> Option<fs::File> {
    let lock = fs::File::create(sys::runtime_dir().join("redmi-dolby.lock")).ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}

/// One at a time changes the running tuning.
pub fn lock() -> std::io::Result<fs::File> {
    let lock = fs::File::create(sys::runtime_dir().join("redmi-dolby.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn pw_cli(args: &[&str]) -> Option<String> {
    let out = Command::new("pw-cli")
        .args(args)
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn find_node() -> Option<String> {
    let want = format!("node.name = \"{TUNING_SINK}\"");
    let cache = sys::runtime_dir().join("redmi-dolby.node");
    if let Some(id) = sys::rd_trim(&cache) {
        let number = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
        if number && pw_cli(&["info", &id]).is_some_and(|t| t.contains(&want)) {
            return Some(id);
        }
    }
    let list = pw_cli(&["ls", "Node"])?;
    let mut id = "";
    for line in list.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("id ") {
            id = rest.split(',').next().unwrap_or("");
        } else if line == want {
            let _ = sys::wr_atomic_str(&cache, &format!("{id}\n"));
            return Some(id.to_string());
        }
    }
    None
}

fn set_live(id: &str, p: &Profile) -> bool {
    let faders = faders(p);
    let Some(running) = pw_cli(&["enum-params", id, "Props"]) else { return false };
    if !faders.iter().all(|(name, _)| running.contains(&format!("\"fade_{name}:Add\""))) {
        return false;
    }
    let values: String =
        faders.iter().map(|(name, v)| format!(" \"fade_{name}:Add\" {v:.6}")).collect();
    pw_cli(&["set-param", id, "Props", &format!("{{ params = [{values} ] }}")]).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(p: &Profile, name: &str) -> f64 {
        faders(p).into_iter().find(|(k, _)| *k == name).unwrap_or_else(|| panic!("no {name}")).1
    }

    #[test]
    fn every_mode_sets_the_same_faders_within_their_range() {
        for m in MODES {
            let f = faders(&profile(&Config::default(), m));
            assert_eq!(f.len(), 7 + tone::PARTS);
            for (name, v) in f.iter().filter(|(n, _)| !n.starts_with("tone")) {
                let max = if name == "boost" { 10.0 } else { FADER_OPEN };
                assert!((FADER_SHUT..=max).contains(v), "{m} {name} {v}");
            }
        }
        assert!(base_profile("nonsense").is_none());
        assert_eq!(profile(&Config::default(), "junk"), base_profile("dynamic").unwrap());
    }

    #[test]
    fn exactly_one_curve_is_open_and_only_off_shuts_the_tuning_out() {
        for m in MODES {
            let p = base_profile(m).unwrap();
            assert_eq!(CURVES.iter().filter(|(n, _)| get(&p, n) == FADER_OPEN).count(), 1, "{m}");
            assert_eq!(get(&p, "wet"), if m == "off" { FADER_SHUT } else { FADER_OPEN });
        }
    }

    #[test]
    fn the_personal_mode_plays_its_slot_and_no_other_mode_does() {
        let mut c = Config { audio_slot: 1, ..Config::default() };
        c.slots[1].eq[0] = 12.0;
        c.slots[1].leveler = false;
        c.slots[1].surround = false;
        let p = profile(&c, "personal");
        assert_eq!((p.tone.eq[0], p.leveler, p.side_db, p.speech_db), (12.0, 0.0, 0.0, 2.0));
        assert_eq!(profile(&c, "movie"), profile(&Config::default(), "movie"));
        c.audio_slot = 0;
        assert_eq!(profile(&c, "personal"), base_profile("personal").unwrap());
    }

    #[test]
    fn the_curve_shows_calibration_and_tone() {
        let mut c = Config { audio_mode: "off".into(), ..Config::default() };
        assert_eq!(curve(&c), [0.0; 20]);
        c.audio_mode = "game".into();
        assert_eq!(curve(&c), CURVES[fir::MAIN].1);
        c.audio_mode = "personal".into();
        c.slots[0].eq = [12.0; 10];
        assert!((curve(&c)[17] - 21.0).abs() < 1e-9);
        c.audio_mode = "music".into();
        assert!((curve(&c)[0] - (5.0 + 1.0 + 157.0 / 16.0 * 0.04)).abs() < 1e-9);
    }

    #[test]
    fn bass_limits_never_exceed_the_file() {
        let g = graph(&base_profile("music").unwrap());
        for (b, th) in REG_LIMITS.iter().enumerate() {
            let al = g.split(&format!("\"al_{b}\" = ")).nth(1).unwrap();
            let al: f64 = al.split_whitespace().next().unwrap().parse().unwrap();
            assert!(al <= lin(*th), "band {b}");
        }
    }

    #[test]
    fn nothing_is_lifted_beyond_the_files_ceiling_plus_the_leveler() {
        for m in MODES {
            let p = base_profile(m).unwrap();
            assert!(get(&p, "boost") <= lin(6.0 + 6.25) + 1e-4, "{m}");
        }
    }

    #[test]
    fn every_link_joins_two_nodes_of_the_graph() {
        let g = graph(&base_profile("movie").unwrap());
        assert!(g.matches("output = \"in_").count() < 32, "more than PipeWire has room for");
        let mut names: Vec<&str> =
            g.split(" name = ").skip(1).filter_map(|s| s.split_whitespace().next()).collect();
        for end in g.split("put = \"").skip(1).filter_map(|s| s.split(':').next()) {
            assert!(names.contains(&end), "{end}");
        }
        let all = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all, "a name is used twice");
    }

    #[test]
    fn paths_are_escaped() {
        assert_eq!(esc("/a/b\"c\\d\ne"), "/a/b\\\"c\\\\de");
    }
}
