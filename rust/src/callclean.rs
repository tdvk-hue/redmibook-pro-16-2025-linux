//! Noise removal for the voices heard in calls: RNNoise, the filter ai-mic uses.
//!
//! It is loaded inside the stream of the app itself (audioconvert.filter-graph), before the
//! volume. So there is no extra output: volume keys, output switching and the speaker tuning
//! never notice it, it works on whatever output is in use, and it can only take away.
//!
//! It damages music. It is there only while the same app also records, and only for call
//! apps and browsers. A browser does not say which tab a sound is from, so music from
//! another tab is cleaned too for as long as the call lasts.
use crate::autoprofile::{short, APPS};
use crate::json::Json;
use std::path::Path;
use std::process::{Command, Stdio};

/// The noise filter, where this system has it (install.sh looks in the same places).
pub fn plugin() -> Option<&'static str> {
    [
        "/usr/lib/ladspa/librnnoise_ladspa.so",
        "/usr/lib64/ladspa/librnnoise_ladspa.so",
        "/usr/lib/x86_64-linux-gnu/ladspa/librnnoise_ladspa.so",
    ]
    .into_iter()
    .find(|p| Path::new(p).exists())
}

const BROWSERS: [&str; 12] = [
    "brave", "chrome", "chromium", "firefox", "firefox-bin", "floorp", "helium", "librewolf",
    "msedge", "opera", "vivaldi-bin", "zen-bin",
];

fn takes_calls(app: &str) -> bool {
    let call_app = APPS.iter().any(|(mode, apps)| *mode == "voice" && apps.contains(&app));
    call_app || BROWSERS.contains(&app)
}

fn prop<'a>(stream: &'a Json, key: &str) -> Option<&'a str> {
    stream.get("properties")?.get(key)?.as_str()
}

/// The names an app goes by. Electron apps are all "electron" but name themselves.
fn names(stream: &Json) -> Vec<String> {
    ["application.process.binary", "application.name"]
        .iter()
        .filter_map(|k| prop(stream, k).map(short))
        .collect()
}

/// Node ids of the streams that can carry a call: heard by a call app or browser, through
/// PulseAudio (the filter runs in its server, never in the app), at the rate RNNoise knows.
fn candidates(playing: &Json) -> Vec<(&str, &Json)> {
    playing
        .as_arr()
        .unwrap_or_default()
        .iter()
        .filter(|s| names(s).iter().any(|n| takes_calls(n)))
        .filter(|s| prop(s, "client.api") == Some("pipewire-pulse"))
        .filter(|s| {
            let spec = s.get("sample_specification").and_then(|v| v.as_str()).unwrap_or("");
            spec.ends_with(" 48000Hz") || spec.ends_with(" 44100Hz")
        })
        .filter_map(|s| Some((prop(s, "object.id")?, s)))
        .collect()
}

/// Whether the app of this stream records, by its process or its name.
fn records(stream: &Json, recording: &Json) -> bool {
    let id = |s: &Json| prop(s, "application.process.binary").map(short);
    recording.as_arr().unwrap_or_default().iter().any(|r| {
        let muted = r.get("corked").and_then(|v| v.as_bool()).unwrap_or(false);
        let same_process = prop(r, "application.process.id") == prop(stream, "application.process.id");
        !muted && id(r) == id(stream) && (same_process || !names(r).contains(&"electron".into()))
    })
}

fn pw_cli(args: &[&str]) -> String {
    let out = Command::new("pw-cli").args(args).env("LC_ALL", "C").stderr(Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn set(node: &str, on: bool) {
    // No voice gate (threshold 0): a quiet word is worth more than a silent pause.
    let graph = if let (true, Some(plugin)) = (on, plugin()) {
        format!(
            r#"{{ nodes = [ {{ type = ladspa name = rnnoise plugin = \"{plugin}\" label = noise_suppressor_mono control = {{ \"VAD Threshold (%)\" = 0.0 }} }} ] }}"#
        )
    } else {
        String::new()
    };
    let param = format!(r#"{{ params = [ "audioconvert.filter-graph.0" "{graph}" ] }}"#);
    pw_cli(&["set-param", node, "Props", &param]);
}

/// The streams cleaned now: node id, and serial because ids are used again.
#[derive(Default)]
pub struct CallClean(Vec<(String, String)>);

fn key(id: &str, stream: &Json) -> (String, String) {
    (id.into(), prop(stream, "object.serial").unwrap_or_default().into())
}

impl CallClean {
    /// Takes over what an earlier run of the service left behind.
    pub fn find(playing: &Json) -> Self {
        let has = |id: &str| pw_cli(&["enum-params", id, "Props"]).contains("\"rnnoise:");
        let all = candidates(playing).into_iter();
        Self(all.filter(|(id, _)| has(id)).map(|(id, s)| key(id, s)).collect())
    }

    pub fn step(&mut self, on: bool, playing: &Json, recording: impl FnOnce() -> Json) {
        let all = candidates(playing);
        self.0.retain(|k| all.iter().any(|(id, s)| key(id, s) == *k));
        let recording = if on && !all.is_empty() { recording() } else { Json::Null };
        for (id, stream) in all {
            let key = key(id, stream);
            let (want, has) = (records(stream, &recording), self.0.iter().position(|k| *k == key));
            match has {
                None if want => {
                    set(id, true);
                    self.0.push(key);
                }
                Some(i) if !want => {
                    set(id, false);
                    self.0.remove(i);
                }
                _ => {}
            }
        }
    }
}

impl Drop for CallClean {
    fn drop(&mut self) {
        for (id, _) in &self.0 {
            set(id, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn stream(binary: &str, pid: u32, more: &str) -> Json {
        json::parse(&format!(
            r#"[{{"corked":false,"sample_specification":"float32le 2ch 48000Hz","properties":{{
            "application.process.binary":"{binary}","application.process.id":"{pid}",
            "client.api":"pipewire-pulse","object.id":"7"{more}}}}}]"#
        ))
        .unwrap()
    }

    fn cleaned(play: &Json, rec: &Json) -> bool {
        candidates(play).iter().any(|(_, s)| records(s, rec))
    }

    #[test]
    fn only_an_app_in_a_call_is_cleaned() {
        let chrome = stream("chrome", 1, "");
        assert!(cleaned(&chrome, &stream("chrome", 1, "")));
        assert!(cleaned(&stream("zoom", 1, ""), &stream("zoom", 2, "")));
        assert!(!cleaned(&chrome, &json::parse("[]").unwrap()));
        // Someone else records: voice typing, OBS.
        assert!(!cleaned(&chrome, &stream("superwhisper", 2, "")));
        // Neither music players nor a recorder that plays back what it records.
        for app in ["spotify", "mpv", "obs"] {
            assert!(!cleaned(&stream(app, 1, ""), &stream(app, 1, "")), "{app}");
        }
    }

    #[test]
    fn electron_apps_are_told_apart() {
        let vesktop = stream("electron", 1, r#","application.name":"vesktop""#);
        assert!(cleaned(&vesktop, &vesktop));
        assert!(!cleaned(&vesktop, &stream("electron", 2, "")));
    }

    #[test]
    fn a_muted_recording_is_no_call() {
        let text = r#"[{"corked":true,"properties":{"application.process.binary":"chrome"}}]"#;
        assert!(!cleaned(&stream("chrome", 1, ""), &json::parse(text).unwrap()));
    }
}
