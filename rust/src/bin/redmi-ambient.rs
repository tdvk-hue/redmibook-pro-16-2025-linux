//! redmi-ambient: Hardened, zero-dependency Rust daemon (~2.8 MB RSS) for Intel ISH
//! ambient light & color temperature (Auto-Brightness, True Tone, Eye Care, manual warmth)
//! plus Smart AC/Battery auto-switching (165 Hz + Balanced <-> 120 Hz + Power-Saver).
use redmibook::config::{AmbientTelemetry, Config};
use redmibook::json::JsonBuilder;
use redmibook::sys::{self, AC_ONLINE, BL_DIR, SYS_DEV};
use std::ffi::{c_int, c_ulong, c_void};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SIGINT: c_int = 2;
const SIGUSR1: c_int = 10;
const SIGTERM: c_int = 15;
const EINTR: c_int = 4;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;
const POLLIN: i16 = 0x0001;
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
            if send_sock("identity") {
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

fn apply_display_hz(cfg: &mut Config, hz: i64) -> bool {
    let cm = if cfg.display_color == "edid" { "edid" } else { "srgb" };
    let vrr = cfg.display_vrr.clamp(0, 2);
    let ok = sys::hypr_apply(
        &format!("hl.monitor({{ output = \"eDP-1\", mode = \"3072x1920@{hz}\", position = \"0x0\", scale = 2, bitdepth = 10, cm = \"{cm}\" }})"),
        "monitor",
        &format!("eDP-1,3072x1920@{hz},0x0,2,bitdepth,10,cm,{cm}"),
    );
    if ok {
        cfg.display_hz = hz;
        let _ = cfg.save();
        let lua = format!(
            "-- Managed by redmi-ctrl (REDMI Book Pro 16 2025 Tianma TL160MDMP03 10-bit 165Hz)\n\
             hl.monitor({{ output = \"eDP-1\", mode = \"3072x1920@{hz}\", position = \"0x0\", scale = 2, bitdepth = 10, cm = \"{cm}\" }})\n\
             hl.config({{ misc = {{ vrr = {vrr} }}, render = {{ cm_auto_hdr = 0 }} }})\n"
        );
        let _ = sys::wr_atomic_str(sys::home_dir().join(".config/hypr/redmi-display.lua"), &lua);
    }
    ok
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

fn apply_ac_profile(on_ac: bool, cfg: &mut Config, is_transition: bool) -> bool {
    if !on_ac {
        if is_transition {
            cfg.ac_hz = cfg.display_hz;
            if let Some(p) = sys::rd_trim(format!("{SYS_DEV}/perf_mode")) {
                if matches!(p.as_str(), "balanced" | "turbo" | "extreme") {
                    cfg.ac_perf = p;
                }
            }
            let _ = cfg.save();
        }
        let hz_ok = if cfg.display_hz != 120 {
            apply_display_hz(cfg, 120)
        } else {
            true
        };
        let _ = Command::new("powerprofilesctl")
            .args(["set", "power-saver"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        hz_ok
    } else {
        let want_hz = cfg.ac_hz;
        let want_perf = cfg.ac_perf.clone();
        let hz_ok = if cfg.display_hz != want_hz {
            apply_display_hz(cfg, want_hz)
        } else {
            true
        };
        // On non-transition AC startup, do not clobber an active Turbo/Extreme mode.
        let cur_perf = sys::rd_trim(format!("{SYS_DEV}/perf_mode")).unwrap_or_default();
        let cur_ppd = current_ppd_profile();
        if is_transition || cur_ppd == "power-saver" || !matches!(cur_perf.as_str(), "turbo" | "extreme") {
            let _ = Command::new("powerprofilesctl")
                .args(["set", "balanced"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        if is_transition && matches!(want_perf.as_str(), "turbo" | "extreme") {
            let _ = sys::wr_line(format!("{SYS_DEV}/perf_mode"), &want_perf);
        }
        hz_ok
    }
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
    let mut last_ac: Option<bool> = None;
    let mut ac_profile_applied = false;
    let mut immediate = false;
    let mut sunset_child: Option<Child> = None;

    while !STOP.load(Ordering::Relaxed) {
        let mut cfg = Config::load();

        // Reap hyprsunset if it exited
        if let Some(ch) = sunset_child.as_mut() {
            if matches!(ch.try_wait(), Ok(Some(_))) {
                sunset_child = None;
            }
        }

        // Smart AC / Battery auto-switch
        let cur_ac = sys::rd_trim(AC_ONLINE).map(|s| s == "1");
        if cfg.auto_ac_profile {
            if let Some(ac) = cur_ac {
                if let Some(prev) = last_ac {
                    if ac != prev {
                        ac_profile_applied = apply_ac_profile(ac, &mut cfg, true);
                    } else if !ac_profile_applied {
                        ac_profile_applied = apply_ac_profile(ac, &mut cfg, false);
                    }
                } else if !ac_profile_applied {
                    ac_profile_applied = apply_ac_profile(ac, &mut cfg, false);
                }
            }
        } else {
            ac_profile_applied = false;
        }
        if cur_ac.is_some() {
            last_ac = cur_ac;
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
                        user_offset = (cp - lux_to_pct(sl)).clamp(-35.0, 35.0);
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

        let want_temp: Option<i64> = if cfg.eye_care {
            Some(4000)
        } else if (3000..6500).contains(&cfg.manual_temp) {
            Some(((cfg.manual_temp as f64 / 50.0).round() * 50.0) as i64)
        } else if cfg.true_tone {
            smooth_k.map(|sk| ((ambient_k_to_screen_k(sk) / 50.0).round() * 50.0) as i64)
        } else {
            None
        };

        if last_temp != Some(want_temp) {
            let big_jump = match (last_temp, want_temp) {
                (Some(Some(prev)), Some(cur)) => (cur - prev).abs() >= 100,
                _ => true,
            };
            if immediate || big_jump {
                if set_temp(want_temp, &mut sunset_child) {
                    last_temp = Some(want_temp);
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
            .opt_i64("applied_k", last_temp.flatten())
            .bool("has_sensor", als_dev.is_some());
        let _ = sys::wr_atomic_str(AmbientTelemetry::path(), &jb.finish());

        // Wait up to 2000 ms, handling both POLLIN and Linux EINTR wakeups cleanly
        let mut pfd = PollFd {
            fd: read_fd,
            events: POLLIN,
            revents: 0,
        };
        let rc = unsafe { poll(&mut pfd, 1, 2000) };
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
