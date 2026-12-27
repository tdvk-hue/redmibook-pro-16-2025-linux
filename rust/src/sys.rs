//! Hardened sysfs, procfs, reentrant user lookup, Hyprland Unix socket, and atomic file helpers.
use std::env;
use std::ffi::{c_char, c_int, CStr};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

pub const SYS_DEV: &str = "/sys/devices/platform/redmi_tm2409";
pub const BAT_DIR: &str = "/sys/class/power_supply/BAT0";
pub const BAT_LIMIT: &str = "/sys/class/power_supply/BAT0/charge_control_end_threshold";
pub const BAT_CAP: &str = "/sys/class/power_supply/BAT0/capacity";
pub const BAT_STATUS: &str = "/sys/class/power_supply/BAT0/status";
pub const AC_ONLINE: &str = "/sys/class/power_supply/ADP1/online";
pub const MOD_LEVEL: &str = "/sys/module/redmi_charge_limit/parameters/level";
pub const BL_DIR: &str = "/sys/class/backlight/intel_backlight";
pub const SPEAKER_SINK: &str =
    "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Speaker__sink";
pub const MIC_SOURCE: &str =
    "alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct Passwd {
    pw_name: *mut c_char,
    pw_passwd: *mut c_char,
    pw_uid: u32,
    pw_gid: u32,
    pw_gecos: *mut c_char,
    pw_dir: *mut c_char,
    pw_shell: *mut c_char,
}

extern "C" {
    fn getuid() -> u32;
    fn getpwuid_r(
        uid: u32,
        pwd: *mut Passwd,
        buf: *mut c_char,
        buflen: usize,
        result: *mut *mut Passwd,
    ) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub uid: u32,
    pub gid: u32,
    pub name: String,
    pub home: PathBuf,
}

/// Thread-safe, reentrant POSIX `getpwuid_r` lookup with null pointer guards.
pub fn lookup_user_reentrant(uid: u32) -> Option<UserInfo> {
    let mut buf_len = 1024usize;
    for _ in 0..4 {
        let mut buf = vec![0u8; buf_len];
        let mut pwd = Passwd {
            pw_name: std::ptr::null_mut(),
            pw_passwd: std::ptr::null_mut(),
            pw_uid: 0,
            pw_gid: 0,
            pw_gecos: std::ptr::null_mut(),
            pw_dir: std::ptr::null_mut(),
            pw_shell: std::ptr::null_mut(),
        };
        let mut result: *mut Passwd = std::ptr::null_mut();
        let rc = unsafe {
            getpwuid_r(
                uid,
                &mut pwd,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                &mut result,
            )
        };
        if rc == 34 /* ERANGE */ {
            buf_len *= 2;
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        if pwd.pw_name.is_null() || pwd.pw_dir.is_null() {
            return None;
        }
        let name = unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned();
        let home = PathBuf::from(
            unsafe { CStr::from_ptr(pwd.pw_dir) }
                .to_string_lossy()
                .into_owned(),
        );
        return Some(UserInfo {
            uid: pwd.pw_uid,
            gid: pwd.pw_gid,
            name,
            home,
        });
    }
    None
}

pub fn current_uid() -> u32 {
    unsafe { getuid() }
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = env::var("HOME") {
        if !h.is_empty() && h.starts_with('/') {
            return PathBuf::from(h);
        }
    }
    lookup_user_reentrant(current_uid())
        .map(|u| u.home)
        .unwrap_or_else(|| PathBuf::from("/nonexistent"))
}

pub fn runtime_dir() -> PathBuf {
    if let Ok(r) = env::var("XDG_RUNTIME_DIR") {
        if !r.is_empty() && r.starts_with('/') {
            return PathBuf::from(r);
        }
    }
    PathBuf::from(format!("/run/user/{}", current_uid()))
}

pub fn state_dir() -> PathBuf {
    home_dir().join(".local/state/redmi-control")
}

pub fn cfg_dir() -> PathBuf {
    home_dir().join(".config/redmi-control")
}

pub fn share_dir() -> PathBuf {
    home_dir().join(".local/share/redmi-control")
}

pub fn rd_trim(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

pub fn rd_i64(path: impl AsRef<Path>) -> Option<i64> {
    rd_trim(path)?.parse().ok()
}

pub fn rd_f64(path: impl AsRef<Path>) -> Option<f64> {
    let n: f64 = rd_trim(path)?.parse().ok()?;
    n.is_finite().then_some(n)
}

/// Omarchy's note that the battery is charged to 100 % this once.
pub fn top_up_note() -> PathBuf {
    home_dir().join(".local/state/omarchy/battery/top-up-once")
}

/// Stop charging at this many per cent; 100 = no limit.
pub fn set_charge_limit(pct: i64) -> std::io::Result<()> {
    if rd_i64(BAT_LIMIT) == Some(pct) {
        return Ok(());
    }
    if pct < 100 && Path::new(MOD_LEVEL).exists() {
        wr_line(MOD_LEVEL, &pct.to_string())?;
    }
    wr_line(BAT_LIMIT, &pct.to_string())
}

/// Write a single-line value to sysfs/procfs in ONE `write(2)` syscall.
/// Using `writeln!` on unbuffered `File` issues two writes (`val` then `\n`),
/// causing Linux sysfs `.store("\n")` to fail with `-EINVAL`.
pub fn wr_line(path: impl AsRef<Path>, val: &str) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).open(path)?;
    let mut buf = Vec::with_capacity(val.len() + 1);
    buf.extend_from_slice(val.as_bytes());
    buf.push(b'\n');
    f.write_all(&buf)
}

/// Collision-free atomic write using a per-PID + per-call unique temporary filename.
pub fn wr_atomic(path: impl AsRef<Path>, content: &[u8]) -> std::io::Result<()> {
    let p = path.as_ref();
    let parent = p.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let fname = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.tmp.{}.{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.flush()?;
        fs::rename(&tmp, p)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

pub fn wr_atomic_str(path: impl AsRef<Path>, content: &str) -> std::io::Result<()> {
    wr_atomic(path, content.as_bytes())
}

/// Locate a live Hyprland or hyprsunset Unix socket. Falls back to scanning
/// `$XDG_RUNTIME_DIR/hypr/*/<name>` when `HYPRLAND_INSTANCE_SIGNATURE` is unset
/// or stale (e.g., daemon started before Hyprland or across compositor restarts).
pub fn hypr_socket_path(name: &str) -> Option<PathBuf> {
    let hypr_root = runtime_dir().join("hypr");
    if let Ok(sig) = env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        if !sig.is_empty() && !sig.contains('/') && !sig.contains("..") {
            let p = hypr_root.join(sig).join(name);
            if p.exists() {
                return Some(p);
            }
        }
    }
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(&hypr_root).ok()?.flatten() {
        let candidate = entry.path().join(name);
        if let Ok(meta) = fs::metadata(&candidate) {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                best = Some((mtime, candidate));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Send a single request over a Hyprland Unix socket and read until EOF (< 0.5 ms).
pub fn unix_ipc(sock_path: &Path, msg: &str) -> Option<String> {
    let mut stream = UnixStream::connect(sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));
    stream.write_all(msg.as_bytes()).ok()?;
    let mut out = String::new();
    stream.read_to_string(&mut out).ok()?;
    Some(out)
}

/// Send a single request over a keep-alive Unix socket (like `.hyprsunset.sock`)
/// and return immediately on the first response chunk (~0.3 ms, never waits for EOF).
pub fn unix_ipc_once(sock_path: &Path, msg: &str) -> Option<String> {
    let mut stream = UnixStream::connect(sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
    stream.write_all(msg.as_bytes()).ok()?;
    let mut buf = [0u8; 256];
    let n = stream.read(&mut buf).ok()?;
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// Apply a Hyprland Lua expression over `.socket.sock`, falling back cleanly to
/// classic `keyword` over socket or `hyprctl` on non-Lua Hyprland builds.
pub fn hypr_apply(lua_expr: &str, kw_name: &str, kw_val: &str) -> bool {
    if let Some(sock) = hypr_socket_path(".socket.sock") {
        if let Some(resp) = unix_ipc(&sock, &format!("eval {lua_expr}")) {
            if resp.trim() == "ok" {
                return true;
            }
        }
        if unix_ipc(&sock, &format!("keyword {kw_name} {kw_val}"))
            .is_some_and(|r| r.trim() == "ok")
        {
            return true;
        }
    }
    if let Ok(out) = Command::new("hyprctl")
        .args(["eval", lua_expr])
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok" {
            return true;
        }
    }
    Command::new("hyprctl")
        .args(["keyword", kw_name, kw_val])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub struct MonitorInfo {
    pub hz: i64,
    pub bit10: bool,
    pub vrr_active: bool,
    pub cm: String,
    /// Scale, position and rotation now; `None` when the built-in screen is off.
    pub place: Option<(f64, i64, i64, i64)>,
}

pub fn current_monitor_info(fallback_hz: i64) -> MonitorInfo {
    let def = MonitorInfo {
        hz: fallback_hz,
        bit10: false,
        vrr_active: false,
        cm: "srgb".into(),
        place: None,
    };
    let raw = hypr_socket_path(".socket.sock")
        .and_then(|s| unix_ipc(&s, "j/monitors"))
        .or_else(|| {
            Command::new("hyprctl")
                .args(["monitors", "-j"])
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
        });
    let Some(text) = raw else { return def };
    let Some(parsed) = crate::json::parse(&text) else {
        return def;
    };
    let Some(arr) = parsed.as_arr() else { return def };
    for m in arr {
        if m.get("name").and_then(|v| v.as_str()) == Some("eDP-1") {
            let hz = m
                .get("refreshRate")
                .and_then(|v| v.as_f64())
                .map(|r| r.round() as i64)
                .unwrap_or(fallback_hz);
            let bit10 = m
                .get("currentFormat")
                .and_then(|v| v.as_str())
                .map(|s| s.contains("101010"))
                .unwrap_or(false);
            let vrr_active = m.get("vrr").and_then(|v| v.as_bool()).unwrap_or(false);
            let cm = m
                .get("colorManagementPreset")
                .and_then(|v| v.as_str())
                .unwrap_or("srgb")
                .to_string();
            return MonitorInfo {
                hz,
                bit10,
                vrr_active,
                cm,
                place: m.get("scale").and_then(|v| v.as_f64()).map(|s| {
                    let at = |k| m.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
                    (s, at("x"), at("y"), at("transform"))
                }),
            };
        }
    }
    def
}

pub struct Temps {
    pub cpu: Option<i64>,
    pub nvme_max: Option<i64>,
    pub nvme1: Option<i64>,
    pub nvme2: Option<i64>,
    pub wifi: Option<i64>,
}

pub fn hwmon_temps() -> Temps {
    let mut cpu = None;
    let mut wifi = None;
    let mut nvmes = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for d in dirs {
            let Some(name) = rd_trim(d.join("name")) else {
                continue;
            };
            let Some(mc) = rd_i64(d.join("temp1_input")) else {
                continue;
            };
            let c = ((mc as f64) / 1000.0).round() as i64;
            if name == "coretemp" {
                cpu = Some(c);
            } else if name == "nvme" {
                nvmes.push(c);
            } else if name.starts_with("iwlwifi") {
                wifi = Some(c);
            }
        }
    }
    Temps {
        cpu,
        nvme_max: nvmes.iter().copied().max(),
        nvme1: nvmes.first().copied(),
        nvme2: nvmes.get(1).copied(),
        wifi,
    }
}

pub fn cpu_ghz() -> Option<f64> {
    let mut sum = 0u64;
    let mut cnt = 0u64;
    for entry in fs::read_dir("/sys/devices/system/cpu").ok()?.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if !s.starts_with("cpu") || !s[3..].bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Some(khz) = rd_i64(entry.path().join("cpufreq/scaling_cur_freq")) {
            if khz > 0 {
                sum += khz as u64;
                cnt += 1;
            }
        }
    }
    (cnt > 0).then(|| (((sum as f64 / cnt as f64) / 1e6) * 100.0).round() / 100.0)
}

/// Probe Intel Arc iGPU across card0..card3 (works for both i915 and xe drivers).
pub fn gpu_freqs() -> (Option<i64>, i64) {
    for n in 0..4 {
        let base = format!("/sys/class/drm/card{n}");
        let cur = rd_i64(format!("{base}/gt_cur_freq_mhz"))
            .or_else(|| rd_i64(format!("{base}/gt/gt0/rps_cur_freq_mhz")))
            .or_else(|| rd_i64(format!("{base}/device/tile0/gt0/freq0/cur_freq")));
        if cur.is_some() {
            let mx = rd_i64(format!("{base}/gt_max_freq_mhz"))
                .or_else(|| rd_i64(format!("{base}/gt/gt0/rps_max_freq_mhz")))
                .or_else(|| rd_i64(format!("{base}/device/tile0/gt0/freq0/max_freq")))
                .unwrap_or(2250);
            return (cur, mx);
        }
    }
    (None, 2250)
}

pub fn ram_info() -> (Option<f64>, Option<f64>, Option<f64>, Option<i64>) {
    let Ok(txt) = fs::read_to_string("/proc/meminfo") else {
        return (None, None, None, None);
    };
    let (mut total, mut avail) = (0u64, 0u64);
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail = rest.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
        }
        if total > 0 && avail > 0 {
            break;
        }
    }
    if total == 0 {
        return (None, None, None, None);
    }
    let used = total.saturating_sub(avail);
    let r1 = |kb: u64| ((kb as f64 / 1048576.0) * 10.0).round() / 10.0;
    let pct = ((used as f64 / total as f64) * 100.0).round() as i64;
    (Some(r1(used)), Some(r1(avail)), Some(r1(total)), Some(pct))
}

pub struct BatDetails {
    pub health_pct: Option<f64>,
    pub full_wh: Option<f64>,
    pub design_wh: Option<f64>,
    pub volts: Option<f64>,
    pub model: String,
}

pub fn battery_details() -> BatDetails {
    let ef = rd_i64(format!("{BAT_DIR}/energy_full"));
    let ed = rd_i64(format!("{BAT_DIR}/energy_full_design"));
    let vn = rd_i64(format!("{BAT_DIR}/voltage_now"));
    let mfr = rd_trim(format!("{BAT_DIR}/manufacturer")).unwrap_or_default();
    let mdl = rd_trim(format!("{BAT_DIR}/model_name")).unwrap_or_default();
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    let full_wh = ef.map(|v| r1(v as f64 / 1e6));
    let design_wh = ed.map(|v| r1(v as f64 / 1e6));
    let health_pct = match (ef, ed) {
        (Some(f), Some(d)) if d > 0 => Some(r1(f as f64 / d as f64 * 100.0)),
        _ => None,
    };
    let volts = vn.map(|v| r1(v as f64 / 1e6));
    let model = [mfr.as_str(), mdl.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    BatDetails {
        health_pct,
        full_wh,
        design_wh,
        volts,
        model,
    }
}

/// The sustained limit that counts: the lower of the processor's and the firmware's.
pub fn cpu_pl1_w() -> Option<i64> {
    ["intel-rapl:0", "intel-rapl-mmio:0"]
        .iter()
        .filter_map(|z| rd_i64(format!("/sys/class/powercap/{z}/constraint_0_power_limit_uw")))
        .min()
        .map(|uw| (uw as f64 / 1e6).round() as i64)
}

/// Read live system power from `power-watch` if installed, falling back directly
/// to `/sys/class/power_supply/BAT0/power_now` so standalone installs always show power.
pub fn live_power_info() -> (Option<f64>, Option<f64>, f64) {
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    let p = home_dir().join(".local/state/power-watch/current.json");
    if let Ok(txt) = fs::read_to_string(p) {
        if let Some(j) = crate::json::parse(&txt) {
            let tw = j.get("total_w").and_then(|v| v.as_f64()).map(r1);
            let ps = j.get("psys_w").and_then(|v| v.as_f64()).map(r1);
            let cw = j.get("charge_w").and_then(|v| v.as_f64()).map(r1).unwrap_or(0.0);
            if tw.is_some() || ps.is_some() {
                return (tw, ps, cw);
            }
        }
    }
    if let Some(uw) = rd_i64(format!("{BAT_DIR}/power_now")) {
        let w = r1((uw.unsigned_abs() as f64) / 1e6);
        let charging = rd_trim(BAT_STATUS).as_deref() == Some("Charging");
        if charging {
            return (Some(w), None, w);
        }
        return (Some(w), Some(w), 0.0);
    }
    (None, None, 0.0)
}

pub fn brightness_info() -> (i64, i64) {
    let cur = rd_i64(format!("{BL_DIR}/brightness"));
    let mx = rd_i64(format!("{BL_DIR}/max_brightness"));
    match (cur, mx) {
        (Some(c), Some(m)) if m > 0 => {
            let f = c as f64 / m as f64;
            ((f * 100.0).round() as i64, (f * 497.0).round() as i64)
        }
        _ => (50, 250),
    }
}

/// The power-profiles-daemon profile that belongs to a firmware mode.
pub fn ppd_for_mode(mode: &str) -> &'static str {
    match mode {
        "quiet" | "saver" => "power-saver",
        "turbo" | "extreme" => "performance",
        _ => "balanced",
    }
}

pub fn set_ppd(profile: &str) -> bool {
    Command::new("powerprofilesctl")
        .args(["set", profile])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// The mode last chosen through this software, to tell Fn+K presses apart.
pub fn perf_pick_path() -> PathBuf {
    runtime_dir().join("redmi-perf.pick")
}

/// Switch the firmware mode and the matching system power profile together.
/// The mode goes first: the driver keeps Turbo/Extreme when the profile follows.
pub fn set_perf(mode: &str) -> std::io::Result<()> {
    let before = rd_trim(perf_pick_path()).unwrap_or_default();
    let _ = wr_atomic_str(perf_pick_path(), mode);
    let res = apply_perf(mode);
    if res.is_err() {
        let _ = wr_atomic_str(perf_pick_path(), &before);
    }
    res
}

/// Written by redmi-keysd (root) when Fn+K picks a mode.
pub const FN_K_PICK: &str = "/run/redmi-keysd.pick";

/// The tuning stopped while the speakers were away; their volume is still to be set.
pub fn speaker_volume_pending_path() -> PathBuf {
    runtime_dir().join("redmi-speaker-volume.pending")
}

/// Request from redmi-ctrl to redmi-ambient for a neutral screen.
pub fn neutral_request_path() -> PathBuf {
    runtime_dir().join("redmi-ambient.neutral")
}

/// Like `set_perf`, without recording the mode as a choice.
pub fn apply_perf(mode: &str) -> std::io::Result<()> {
    let node = format!("{SYS_DEV}/perf_mode");
    wr_line(&node, mode)?;
    set_ppd(ppd_for_mode(mode));
    if rd_trim(&node).as_deref() != Some(mode) {
        wr_line(&node, mode)?;
    }
    Ok(())
}

/// Safely wake `redmi-ambient` via `SIGUSR1` after validating PID bounds and `/proc/<pid>/comm`.
/// Returns whether the service is running to act on the change.
pub fn wake_ambient() -> bool {
    let pid_path = runtime_dir().join("redmi-ambient.pid");
    if let Some(pid) = rd_i64(&pid_path) {
        if pid > 1 && pid <= i32::MAX as i64 {
            let comm = rd_trim(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm == "redmi-ambient" {
                if unsafe { kill(pid as c_int, 10 /* SIGUSR1 */) } == 0 {
                    return true;
                }
            }
        }
    }
    // Not running: start it, it reads the settings by itself.
    Command::new("systemctl")
        .args(["--user", "start", "redmi-ambient.service"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
