//! Watches which apps play and record, for the automatic sound profile and the noise removal
//! in calls. redmi-ambient runs it while one of them is on; between sounds it only waits.
use crate::autoprofile::AutoProfile;
use crate::callclean::CallClean;
use crate::config::Config;
use crate::json::{self, Json};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const SOON: Duration = Duration::from_secs(1);

fn pactl(args: &[&str]) -> Command {
    let mut c = Command::new("pactl");
    c.args(args).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null());
    c
}

fn list(what: &str) -> Json {
    let out = pactl(&["-f", "json", "list", what]).output().ok();
    out.and_then(|o| json::parse(&String::from_utf8_lossy(&o.stdout))).unwrap_or(Json::Null)
}

fn follow(events: Receiver<()>) {
    let mut profile = AutoProfile::default();
    let mut calls = CallClean::find(&list("sink-inputs"));
    loop {
        let cfg = Config::load();
        let playing = list("sink-inputs");
        calls.step(cfg.call_clean, &playing, || list("source-outputs"));
        let event = if cfg.audio_auto && profile.step(&playing) {
            events.recv_timeout(SOON)
        } else {
            events.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        if event == Err(RecvTimeoutError::Disconnected) {
            return;
        }
        while events.try_recv().is_ok() {}
    }
}

struct Running {
    server: Child,
    wake: Sender<()>,
    worker: JoinHandle<()>,
    settings: (bool, bool),
}

#[derive(Default)]
pub struct SoundWatch(Option<Running>);

impl SoundWatch {
    /// Called often: starts, stops, passes on changed settings, and starts again if the
    /// sound server restarted.
    pub fn run(&mut self, cfg: &Config) {
        let settings = (cfg.audio_auto, cfg.call_clean);
        let on = settings.0 || settings.1;
        if let Some(r) = &mut self.0 {
            if !on || !matches!(r.server.try_wait(), Ok(None)) {
                self.stop();
            } else if r.settings != settings {
                r.settings = settings;
                let _ = r.wake.send(());
            }
        }
        if !on || self.0.is_some() {
            return;
        }
        let Ok(mut server) = pactl(&["subscribe"]).stdout(Stdio::piped()).spawn() else { return };
        let Some(out) = server.stdout.take() else { return };
        let (wake, events) = mpsc::channel();
        let tell = wake.clone();
        thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let sound = line.contains("sink-input") || line.contains("source-output");
                if sound && tell.send(()).is_err() {
                    return;
                }
            }
        });
        let worker = thread::spawn(move || follow(events));
        self.0 = Some(Running { server, wake, worker, settings });
    }

    /// Returns when the calls are as they were.
    pub fn stop(&mut self) {
        if let Some(mut r) = self.0.take() {
            let _ = r.server.kill();
            let _ = r.server.wait();
            drop(r.wake);
            let _ = r.worker.join();
        }
    }
}
