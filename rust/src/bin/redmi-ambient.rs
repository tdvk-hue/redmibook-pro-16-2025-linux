//! redmi-ambient: Hardened, zero-dependency Rust daemon (~2.8 MB RSS) for Intel ISH
//! ambient light & color temperature (Auto-Brightness, True Tone, Eye Care, manual warmth)
//! plus the automatic sound profile, noise removal in calls and Smart AC/Battery auto-switching (165 Hz + Balanced <-> 120 Hz + Power-Saver).
use redmibook::config::{AmbientTelemetry, Config};
use redmibook::display::apply_display;
use redmibook::json::JsonBuilder;
use redmibook::soundwatch::SoundWatch;
use redmibook::sys::{self, AC_ONLINE, BL_DIR, SYS_DEV};
use std::ffi::{c_int, c_ulong, c_void};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SIGINT: c_int = 2;
const SIGUSR1: c_int = 10;
const SIGTERM: c_int = 15;
const EINTR: c_int = 4;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;
const POLLIN: i16 = 0x0001;
const POLLPRI: i16 = 0x0002;
const SA_RESTART: c_int = 0x1000_0000;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
struct SigSet {
    val: [c_ulong; 16],
}

/// Matches glibc's `struct sigaction` on x86_64 Linux (`/usr/include/bits/sigaction.h`).
#[repr(C)]
struct SigAction {
    sa_handler: extern "C" fn(c_int),
    sa_mask: SigSet,
    sa_flags: c_int,
    sa_restorer: *const c_void,
}

extern "C" {
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn sigaction(sig: c_int, act: *const SigAction, old: *mut SigAction) -> c_int;
}

static STOP: AtomicBool = AtomicBool::new(false);
static WOKE: AtomicBool = AtomicBool::new(false);
static WAKE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_stop(_: c_int) {
    STOP.store(true, Ordering::Relaxed);
    let fd = WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = 1u8;
        unsafe {
            let _ = write(fd, (&b as *const u8) as *const c_void, 1);
        }
    }
}

extern "C" fn handle_wake(_: c_int) {
    WOKE.store(true, Ordering::Relaxed);
    let fd = WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b = 2u8;
        unsafe {
            let _ = write(fd, (&b as *const u8) as *const c_void, 1);
        }
    }
}

fn install_signal(sig: c_int, handler: extern "C" fn(c_int)) {
    let sa = SigAction {
        sa_handler: handler,
        sa_mask: SigSet { val: [0; 16] },
        sa_flags: SA_RESTART,
        sa_restorer: std::ptr::null(),
    };
    if unsafe { sigaction(sig, &sa, std::ptr::null_mut()) } != 0 {
        eprintln!(
            "redmi-ambient: sigaction({sig}) failed: {}",
            io::Error::last_os_error()
        );
        std::process::exit(1);
    }
}

fn find_sensors() -> (Option<PathBuf>, Option<PathBuf>) {
    let mut als = None;
    let mut cct = None;
    if let Ok(entries) = fs::read_dir("/sys/bus/iio/devices") {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.starts_with("iio:device"))
                    .unwrap_or(false)
            })
            .collect();
        dirs.sort();
        for d in dirs {
            if d.join("in_colortemp_raw").exists() {
                cct = Some(d.clone());
            }
            if d.join("in_illuminance_raw").exists() && als.is_none() {
                als = Some(d);
            }
        }
    }
    (cct.clone().or(als), cct)
}

fn read_ambient(als: Option<&Path>, cct: Option<&Path>) -> (Option<f64>, Option<f64>) {
    let lux = als.and_then(|d| {
        let raw = sys::rd_f64(d.join("in_illuminance_raw"))?;
        let sc = sys::rd_f64(d.join("in_illuminance_scale")).unwrap_or(1.0);
        Some((raw * sc).max(0.0))
    });
    let kelvin = cct.and_then(|d| {
        let raw = sys::rd_f64(d.join("in_colortemp_raw"))?;
        let sc = sys::rd_f64(d.join("in_colortemp_scale")).unwrap_or(1.0);
        let k = raw * sc;
        (1500.0..=15000.0).contains(&k).then_some(k)
    });
    (lux, kelvin)
}

fn set_bl_pct(pct: f64) {
    let p = pct.clamp(4.0, 100.0).round() as i64;
    let _ = Command::new("brightnessctl")
        .args(["-q", "set", &format!("{p}%")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Apply color temperature via `.hyprsunset.sock` (~0.3 ms). Returns true on success
/// so callers only advance `last_temp` when the change actually landed, and retains
/// any spawned `hyprsunset` child so it is properly reaped without zombies.
fn set_temp(kelvin: Option<i64>, sunset_child: &mut Option<Child>) -> bool {
    if let Some(ch) = sunset_child.as_mut() {
        if matches!(ch.try_wait(), Ok(Some(_))) {
            *sunset_child = None;
        }
    }

    let send_sock = |msg: &str| -> bool {
        sys::hypr_socket_path(".hyprsunset.sock")
            .and_then(|s| sys::unix_ipc_once(&s, msg))
            .is_some()
    };

    match kelvin {
        None => {
            // Identity alone leaves the old number behind for whoever asks.
            if send_sock("temperature 6500") && send_sock("identity") {
                return true;
            }
            let running = Command::new("pgrep")
                .args(["-x", "hyprsunset"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !running {
                return true; // Already at neutral identity
            }
            Command::new("hyprctl")
                .args(["hyprsunset", "identity"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        }
        Some(k) => {
            let msg = format!("temperature {k}");
            if send_sock(&msg) {
                return true;
            }
            if sunset_child.is_none() {
                if let Ok(ch) = Command::new("hyprsunset")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    *sunset_child = Some(ch);
                }
            }
            for _ in 0..24 {
                thread::sleep(Duration::from_millis(25));
                if send_sock(&msg) {
                    return true;
                }
            }
            false
        }
    }
}

fn lux_to_pct(lux: f64) -> f64 {
    if lux <= 0.5 {
        return 12.0;
    }
    (12.0 + 26.5 * (1.0 + lux).log10()).clamp(10.0, 100.0)
}

fn ambient_k_to_screen_k(room_k: f64) -> f64 {
    let t = ((room_k - 2700.0) / (6800.0 - 2700.0)).clamp(0.0, 1.0);
    4850.0 + t * (6500.0 - 4850.0)
}

fn current_ppd_profile() -> String {
    Command::new("powerprofilesctl")
        .arg("get")
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// On-screen message for a mode picked outside the panel, like Fn+K.
fn show_mode(mode: &str) {
    let no = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .is_some_and(|v| ["nb", "nn", "no"].iter().any(|l| v.starts_with(l)));
    let name = match (mode, no) {
        ("quiet", true) => "Stille",
        ("quiet", false) => "Quiet",
        ("saver", true) => "Sparing",
        ("saver", false) => "Power saver",
        ("turbo", _) => "Turbo",
        ("extreme", true) => "Ekstrem",
        ("extreme", false) => "Extreme",
        _ => "Smart",
    };
    let _ = Command::new("omarchy-osd")
        .args(["-m", name])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Omarchy remembers a power profile for the charger and one for the battery, and sets it
/// each time its bar starts. Keep its note the same as the mode in use, or it undoes it.
fn tell_omarchy(ac: bool, profile: &str) {
    let omarchy = sys::home_dir().join(".local/state/omarchy");
    let note = omarchy.join("powerprofiles").join(if ac { "ac" } else { "battery" });
    if omarchy.is_dir() && sys::rd_trim(&note).as_deref() != Some(profile) {
        let _ = sys::wr_atomic_str(note, &format!("{profile}\n"));
    }
}

/// UPower only knows one limit, the one in its hardware list, and uses it at startup and
/// when Omarchy ends a full charge. Put the chosen one back.
fn keep_charge_limit(cfg: &Config, first_look: bool) {
    let Some(now) = sys::rd_i64(sys::BAT_LIMIT) else { return };
    let chosen = cfg.charge_limit;
    // 100 means it was turned off elsewhere: leave that alone.
    if chosen == 0 || now == chosen || now >= 100 || sys::top_up_note().exists() {
        return;
    }
    if chosen == 100 && !first_look {
        let _ = Config::update(|c| c.charge_limit = now); // turned on elsewhere
    } else if let Err(e) = sys::set_charge_limit(chosen) {
        eprintln!("redmi-ambient: charge limit {chosen}: {e}");
    }
}

/// After a charger change Omarchy sets a power profile of its own a moment
/// later. Hold the chosen mode through that, then let go.
struct Settle {
    mode: String,
    since: SystemTime,
    hold_until: Instant,
    give_up: Instant,
}

const HOLD: Duration = Duration::from_secs(8);
/// Extreme is refused until a newly connected charger has reported its wattage.
const PATIENCE: Duration = Duration::from_secs(25);

impl Settle {
    fn start(mode: &str) -> Self {
        let _ = sys::wr_atomic_str(sys::perf_pick_path(), mode);
        let now = Instant::now();
        Self {
            mode: mode.into(),
            since: SystemTime::now(),
            hold_until: now + HOLD,
            give_up: now + PATIENCE,
        }
    }

    /// Returns false when done.
    fn step(&self) -> bool {
        if sys::rd_trim(sys::perf_pick_path()).as_deref() != Some(self.mode.as_str()) {
            return false; // the user picked something else meanwhile
        }
        let fn_k = fs::metadata(sys::FN_K_PICK).and_then(|m| m.modified());
        if fn_k.is_ok_and(|t| t > self.since) {
            return false; // Fn+K, handled below as any outside pick
        }
        let cur = sys::rd_trim(format!("{SYS_DEV}/perf_mode"));
        let is = |m: &str| cur.as_deref() == Some(m);
        let mut there = is(&self.mode);
        if !there {
            there = sys::apply_perf(&self.mode).is_ok();
            if !there && !is("turbo") {
                let _ = sys::apply_perf("turbo");
            }
        }
        let now = Instant::now();
        now < self.hold_until || (!there && now < self.give_up)
    }
}

/// Runtime note of the charger state last acted on. It is gone after a reboot,
/// and names the desktop session, so every login applies the saved choices but a
/// service restart changes nothing.
fn ac_note() -> PathBuf {
    sys::runtime_dir().join("redmi-ambient.ac")
}

fn ac_state(ac: bool) -> String {
    let session = sys::hypr_socket_path(".socket.sock")
        .and_then(|p| Some(p.parent()?.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    format!("{} {session}", if ac { "1" } else { "0" })
}

/// Warmth on screen now; `None` when hyprsunset is not running.
fn screen_kelvin() -> Option<i64> {
    let sock = sys::hypr_socket_path(".hyprsunset.sock")?;
    sys::unix_ipc_once(&sock, "temperature")?.trim().parse().ok()
}

/// Omarchy counts 6000 K and up as neutral.
const NEUTRAL_K: i64 = 6000;

/// What was set, on which hyprsunset, and both clocks then: only the wall clock
/// runs during sleep.
struct SetWarmth {
    kelvin: i64,
    id: Option<u64>,
    wall: SystemTime,
    awake: Instant,
}

impl SetWarmth {
    fn now(kelvin: i64) -> Self {
        Self { kelvin, id: sunset_id(), wall: SystemTime::now(), awake: Instant::now() }
    }

    fn slept_minutes(&self) -> i64 {
        let wall = self.wall.elapsed().unwrap_or_default();
        (wall.saturating_sub(self.awake.elapsed()).as_secs() / 60) as i64
    }
}

/// Whether the warmth on screen is still the one set here.
#[derive(PartialEq)]
enum Warmth {
    Ours,
    /// hyprsunset died, was restarted or ran its daily profile: set it again.
    Lost,
    /// Someone chose another one, e.g. with Omarchy's night light.
    Changed,
}

fn sunset_id() -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(sys::hypr_socket_path(".hyprsunset.sock")?).ok().map(|m| m.ino())
}

fn check_warmth(set: &SetWarmth) -> Warmth {
    if set.id.is_none() || sunset_id() != set.id {
        return Warmth::Lost;
    }
    match screen_kelvin() {
        // Its daily profile may clear the screen and still report our number.
        Some(k) if k == set.kelvin && !at_profile_time(0) => Warmth::Ours,
        Some(_) if !at_profile_time(set.slept_minutes()) => Warmth::Changed,
        _ => Warmth::Lost,
    }
}

/// Whether a time in hyprsunset.conf passed within the last minute. Its timer
/// stands still during sleep, so it can be late by as long as that lasted.
fn at_profile_time(slept_minutes: i64) -> bool {
    let conf = fs::read_to_string(sys::home_dir().join(".config/hypr/hyprsunset.conf"));
    let now = Command::new("date")
        .arg("+%H:%M")
        .output()
        .ok()
        .and_then(|o| minutes(&String::from_utf8_lossy(&o.stdout)));
    match (conf, now) {
        (Ok(c), Some(n)) => profile_times(&c).iter().any(|t| (n - t).rem_euclid(24 * 60) <= 1 + slept_minutes),
        _ => false,
    }
}

fn minutes(hhmm: &str) -> Option<i64> {
    let (h, m) = hhmm.trim().split_once(':')?;
    Some(h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?)
}

fn profile_times(conf: &str) -> Vec<i64> {
    conf.lines()
        .filter_map(|l| {
            let (k, v) = l.split('#').next()?.split_once('=')?;
            (k.trim() == "time").then(|| minutes(v))?
        })
        .collect()
}

fn main() {
    let _ = fs::create_dir_all(sys::state_dir());
    let pid_path = sys::runtime_dir().join("redmi-ambient.pid");
    let _ = sys::wr_atomic_str(&pid_path, &format!("{}\n", std::process::id()));

    let mut fds = [-1 as c_int; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK | O_CLOEXEC) } != 0 {
        eprintln!("redmi-ambient: pipe2 failed: {}", io::Error::last_os_error());
        std::process::exit(1);
    }
    let (read_fd, write_fd) = (fds[0], fds[1]);
    WAKE_FD.store(write_fd, Ordering::Relaxed);
    install_signal(SIGTERM, handle_stop);
    install_signal(SIGINT, handle_stop);
    install_signal(SIGUSR1, handle_wake);

    let (als_dev, cct_dev) = find_sensors();
    let mut smooth_lux: Option<f64> = None;
    let mut smooth_k: Option<f64> = None;
    let mut last_set_bl: Option<f64> = None;
    let mut user_offset = 0.0f64;
    let mut last_temp: Option<Option<i64>> = None;
    let mut last_auto_on = false;
    let mut last_ac = sys::rd_trim(ac_note()).and_then(|s| {
        [true, false].into_iter().find(|ac| ac_state(*ac) == s)
    });
    let mut auto_was_on: Option<bool> = None;
    let mut settle: Option<Settle> = None;
    let mut want_hz: Option<i64> = None;
    let mut set_warmth: Option<SetWarmth> = None;
    let mut last_mode: Option<String> = None;
    let mut immediate = false;
    let mut sunset_child: Option<Child> = None;
    let mut sound_watch = SoundWatch::default();
    let mut first_look = true;
    let mut ac_since = Instant::now();

    // The kernel signals every mode change here, so Fn+K shows at once.
    let profile = fs::File::open("/sys/firmware/acpi/platform_profile").ok();

    while !STOP.load(Ordering::Relaxed) {
        let mut cfg = Config::load();
        sound_watch.run(&cfg);
        keep_charge_limit(&cfg, std::mem::take(&mut first_look));

        // Reap hyprsunset if it exited
        if let Some(ch) = sunset_child.as_mut() {
            if matches!(ch.try_wait(), Ok(Some(_))) {
                sunset_child = None;
            }
        }

        // Smart AC / Battery auto-switch: at login, on every plug or unplug and
        // when it is turned on.
        let cur_ac = sys::rd_trim(AC_ONLINE).map(|s| s == "1");
        let turned_on = cfg.auto_ac_profile && auto_was_on == Some(false);
        auto_was_on = Some(cfg.auto_ac_profile);
        if let Some(ac) = cur_ac {
            if cfg.auto_ac_profile && (turned_on || last_ac != Some(ac)) {
                settle = Some(Settle::start(if ac { &cfg.ac_perf } else { "saver" }));
                want_hz = Some(if ac { cfg.ac_hz } else { 120 });
            }
            if last_ac != Some(ac) {
                last_ac = Some(ac);
                ac_since = Instant::now();
                let _ = sys::wr_atomic_str(ac_note(), &ac_state(ac));
            }
        }
        if !cfg.auto_ac_profile {
            settle = None;
            want_hz = None;
        }
        if settle.as_ref().is_some_and(|s| !s.step()) {
            settle = None;
        }
        // Waits here while the built-in screen is off (lid closed).
        if let Some(hz) = want_hz {
            let mut c = cfg.clone();
            c.display_hz = hz;
            if cfg.display_hz == hz || apply_display(&c, "hz") {
                want_hz = None;
                if let Ok(c) = Config::update(|c| c.display_hz = hz) {
                    cfg = c;
                }
            }
        }

        // Fn+K (redmi-keysd) changes the firmware mode: let the system profile follow.
        if let Some(f) = &profile {
            use std::os::unix::fs::FileExt;
            let _ = f.read_at(&mut [0u8; 32], 0); // arm the signal
        }
        let mode = sys::rd_trim(format!("{SYS_DEV}/perf_mode"));
        if mode != last_mode {
            if let (Some(m), Some(_), None) = (&mode, &last_mode, &settle) {
                let want = sys::ppd_for_mode(m);
                if current_ppd_profile() != want {
                    sys::set_ppd(want);
                }
                // Picked outside the panel (Fn+K, system menu): show and remember it.
                if sys::rd_trim(sys::perf_pick_path()).as_deref() != Some(m.as_str()) {
                    let _ = sys::wr_atomic_str(sys::perf_pick_path(), m);
                    show_mode(m);
                    if cur_ac == Some(true) && m != "saver" {
                        let _ = Config::update(|c| c.ac_perf = m.clone());
                    }
                }
            }
            last_mode = mode;
        }

        // At login and after a charger change Omarchy first sets what it remembers.
        if let (Some(ac), Some(m), None, true) =
            (cur_ac, &last_mode, &settle, ac_since.elapsed() > HOLD)
        {
            tell_omarchy(ac, sys::ppd_for_mode(m));
        }

        // Ambient light & color temperature sensors
        let (lux, kelvin) = read_ambient(als_dev.as_deref(), cct_dev.as_deref());
        if let Some(l) = lux {
            smooth_lux = Some(match smooth_lux {
                Some(prev) => prev * 0.72 + l * 0.28,
                None => l,
            });
        }
        if let Some(k) = kelvin {
            smooth_k = Some(match smooth_k {
                Some(prev) => prev * 0.8 + k * 0.2,
                None => k,
            });
        }

        let cur_pct = match (
            sys::rd_f64(format!("{BL_DIR}/brightness")),
            sys::rd_f64(format!("{BL_DIR}/max_brightness")),
        ) {
            (Some(c), Some(m)) if m > 0.0 => Some(c / m * 100.0),
            _ => None,
        };

        if cfg.auto_brightness {
            if let (Some(sl), Some(cp)) = (smooth_lux, cur_pct) {
                if !last_auto_on {
                    user_offset = 0.0;
                    last_set_bl = None;
                } else if let Some(lsb) = last_set_bl {
                    if (cp - lsb).abs() >= 3.5 {
                        user_offset = (cp - lux_to_pct(sl)).clamp(-90.0, 90.0);
                    }
                }
                let target = (lux_to_pct(sl) + user_offset).clamp(6.0, 100.0);
                if last_set_bl.is_none() || (target - cp).abs() >= 2.5 {
                    let lim = if immediate { 15.0 } else { 6.0 };
                    let step = cp + (target - cp).clamp(-lim, lim);
                    set_bl_pct(step);
                    last_set_bl = Some(step.round());
                }
            }
        } else {
            last_set_bl = None;
        }
        last_auto_on = cfg.auto_brightness;

        if let Some(set) = &set_warmth {
            match check_warmth(set) {
                Warmth::Ours => {}
                Warmth::Lost => last_temp = None,
                Warmth::Changed => {
                    // The other choice wins, and the panel shows it.
                    set_warmth = None;
                    last_temp = Some(None);
                    if let Ok(c) = Config::update(|c| {
                        c.eye_care = false;
                        c.true_tone = false;
                        c.manual_temp = 0;
                    }) {
                        cfg = c;
                    }
                }
            }
        }

        let want_temp: Option<i64> = if cfg.eye_care {
            Some(4000)
        } else if (3000..6500).contains(&cfg.manual_temp) {
            Some(((cfg.manual_temp as f64 / 50.0).round() * 50.0) as i64)
        } else if cfg.true_tone {
            smooth_k.map(|sk| ((ambient_k_to_screen_k(sk) / 50.0).round() * 50.0) as i64)
        } else {
            None
        };

        if sys::speaker_volume_pending_path().exists() {
            let ctrl = sys::home_dir().join(".local/bin/redmi-ctrl");
            let _ = Command::new(ctrl).arg("tuning-stopped").stderr(Stdio::null()).status();
        }

        if fs::remove_file(sys::neutral_request_path()).is_ok() && want_temp.is_none() {
            last_temp = None;
        }

        if last_temp != Some(want_temp) {
            let big_jump = match (last_temp, want_temp) {
                (Some(Some(prev)), Some(cur)) => (cur - prev).abs() >= 100,
                _ => true,
            };
            if immediate || big_jump {
                if set_temp(want_temp, &mut sunset_child) {
                    last_temp = Some(want_temp);
                    set_warmth = want_temp.map(SetWarmth::now);
                }
            }
        }

        immediate = false;
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut jb = JsonBuilder::new();
        jb.i64("t", now_s)
            .opt_f64("lux", smooth_lux.map(|v| (v * 10.0).round() / 10.0))
            .opt_i64("kelvin", smooth_k.map(|v| v.round() as i64))
            .opt_i64("applied_k", screen_kelvin().filter(|k| *k < NEUTRAL_K || set_warmth.is_some()))
            .bool("has_sensor", als_dev.is_some());
        let _ = sys::wr_atomic_str(AmbientTelemetry::path(), &jb.finish());

        // Wait up to 2000 ms, handling both POLLIN and Linux EINTR wakeups cleanly
        use std::os::fd::AsRawFd;
        let mut pfd = [
            PollFd {
                fd: read_fd,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: profile.as_ref().map_or(-1, |f| f.as_raw_fd()),
                events: POLLPRI,
                revents: 0,
            },
        ];
        let rc = unsafe { poll(pfd.as_mut_ptr(), 2, if settle.is_some() { 400 } else { 2000 }) };
        let got_eintr = rc < 0 && io::Error::last_os_error().raw_os_error() == Some(EINTR);
        if rc > 0 || got_eintr || WOKE.swap(false, Ordering::Relaxed) {
            let mut drain = [0u8; 64];
            let mut drained_any = false;
            unsafe {
                while read(read_fd, drain.as_mut_ptr() as *mut c_void, drain.len()) > 0 {
                    drained_any = true;
                }
            }
            if drained_any || got_eintr {
                immediate = true;
            }
        }
    }

    sound_watch.stop();
    if let Some(mut ch) = sunset_child {
        let _ = ch.kill();
        let _ = ch.wait();
    }
    unsafe {
        WAKE_FD.store(-1, Ordering::Relaxed);
        close(read_fd);
        close(write_fd);
    }
    let _ = fs::remove_file(&pid_path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hyprsunset_profile_times() {
        let c = "# time = 01:00\nprofile {\n    time = 07:00\n}\nprofile {\n time=21:30 # dusk\n}";
        assert_eq!(profile_times(c), vec![420, 1290]);
    }

    #[test]
    fn lux_curve_is_monotonic_and_bounded() {
        assert!((lux_to_pct(0.0) - 12.0).abs() < 1e-6);
        assert!(lux_to_pct(10.0) < lux_to_pct(100.0));
        assert!(lux_to_pct(100.0) < lux_to_pct(1000.0));
        assert!(lux_to_pct(100_000.0) <= 100.0);
    }

    #[test]
    fn true_tone_curve_clamps_cleanly() {
        assert!((ambient_k_to_screen_k(2000.0) - 4850.0).abs() < 1e-6);
        assert!((ambient_k_to_screen_k(9000.0) - 6500.0).abs() < 1e-6);
        let mid = ambient_k_to_screen_k(4750.0);
        assert!(mid > 5400.0 && mid < 5900.0);
    }
}
