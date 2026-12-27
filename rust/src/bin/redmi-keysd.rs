//! redmi-keysd: Hardened, zero-dependency Rust root daemon (~2.5 MB RSS) for
//! REDMI Book Pro 16 2025 (TM2409) WMI hotkeys & zero-loop Mic-Mute LED sync:
//!   - 75009 (Settings key, WMI 0x25) -> KEY_PROG1 (XF86Launch1)
//!   - 257   (Screenshot,   WMI 0x01) -> KEY_SYSRQ (Print)
//!   - 8449  (Mic-Mute ON,  WMI 0x002101) -> PipeWire mute=1 + OSD
//!   - 73985 (Mic-Mute OFF, WMI 0x012101) -> PipeWire mute=0 + OSD
//!   - /run/redmi-keys.fifo (< > | §) -> virtual keyboard tap
//!   - pactl subscribe watcher -> syncs software mic mute to redmi::micmute LED
//!
//! Security hardening:
//!   - All privileged FDs (/dev/uinput, /dev/kmsg, FIFO) opened with O_CLOEXEC
//!   - Child commands drop root supplementary groups via setgroups(0, NULL)
//!   - Reentrant getpwuid_r() user lookup + dynamic active desktop UID discovery
//!   - Graceful SIGTERM/SIGINT teardown (kills pactl, UI_DEV_DESTROY, unlinks FIFO)
use redmibook::sys::{self, UserInfo};
use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const FIFO_PATH: &str = "/run/redmi-keys.fifo";
const LED_DIR: &str = "/sys/class/leds/redmi::micmute";
const MIC_SOURCE: &str =
    "alsa_input.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__Mic1__source";

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const KEY_GRAVE: u16 = 41;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_102ND: u16 = 86;
const KEY_SYSRQ: u16 = 99;
const KEY_PROG1: u16 = 148;

const UI_SET_EVBIT: c_ulong = 0x4004_5564;
const UI_SET_KEYBIT: c_ulong = 0x4004_5565;
const UI_DEV_SETUP: c_ulong = 0x405C_5503;
const UI_DEV_CREATE: c_ulong = 0x5501;
const UI_DEV_DESTROY: c_ulong = 0x5502;

const O_RDONLY: c_int = 0;
const O_WRONLY: c_int = 1;
const O_RDWR: c_int = 2;
const O_NONBLOCK: c_int = 0o4000;
const O_CLOEXEC: c_int = 0o2000000;
const SEEK_END: c_int = 2;
const POLLIN: i16 = 0x0001;
const POLLERR: i16 = 0x0008;
const SIGINT: c_int = 2;
const SIGTERM: c_int = 15;
const EINTR: c_int = 4;
const EPIPE: c_int = 32;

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

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

#[repr(C)]
struct InputEvent {
    tv_sec: i64,
    tv_usec: i64,
    kind: u16,
    code: u16,
    value: i32,
}

extern "C" {
    fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
    fn mkfifo(path: *const c_char, mode: u32) -> c_int;
    fn chown(path: *const c_char, owner: u32, group: u32) -> c_int;
    fn unlink(path: *const c_char) -> c_int;
    fn setgroups(size: usize, list: *const u32) -> c_int;
    fn setgid(gid: u32) -> c_int;
    fn setuid(uid: u32) -> c_int;
    fn sigaction(sig: c_int, act: *const SigAction, old: *mut SigAction) -> c_int;
    fn kill(pid: c_int, sig: c_int) -> c_int;
}

static STOP: AtomicBool = AtomicBool::new(false);
static PACTL_PID: AtomicI32 = AtomicI32::new(-1);

extern "C" fn handle_stop(_: c_int) {
    STOP.store(true, Ordering::SeqCst);
    let pid = PACTL_PID.load(Ordering::SeqCst);
    if pid > 1 {
        unsafe {
            kill(pid, SIGTERM);
        }
    }
}

fn install_stop_handlers() {
    let sa = SigAction {
        sa_handler: handle_stop,
        sa_mask: SigSet { val: [0; 16] },
        sa_flags: 0,
        sa_restorer: std::ptr::null(),
    };
    for sig in [SIGTERM, SIGINT] {
        if unsafe { sigaction(sig, &sa, std::ptr::null_mut()) } != 0 {
            eprintln!(
                "redmi-keysd: sigaction({sig}) failed: {}",
                io::Error::last_os_error()
            );
            std::process::exit(1);
        }
    }
}

/// Detect the active desktop session UID dynamically:
/// 1. Explicit `REDMI_KEYSD_UID` env override
/// 2. Active seat0 session UID from `/run/systemd/seats/seat0` (`ACTIVE_UID=`)
/// 3. First `/run/user/<uid>` with `uid >= 1000` and a live session D-Bus socket
/// 4. Fallback UID 1000
fn detect_active_uid() -> u32 {
    if let Ok(s) = std::env::var("REDMI_KEYSD_UID") {
        if let Ok(u) = s.trim().parse::<u32>() {
            if u >= 1000 {
                return u;
            }
        }
    }
    if let Ok(seat) = fs::read_to_string("/run/systemd/seats/seat0") {
        for line in seat.lines() {
            if let Some(rest) = line.strip_prefix("ACTIVE_UID=") {
                if let Ok(u) = rest.trim().parse::<u32>() {
                    if u >= 1000 {
                        return u;
                    }
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/run/user") {
        let mut uids: Vec<u32> = entries
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&u| u >= 1000 && Path::new(&format!("/run/user/{u}/bus")).exists())
            .collect();
        uids.sort_unstable();
        if let Some(&u) = uids.first() {
            return u;
        }
    }
    1000
}

fn user_cmd(ctx: &UserInfo, bin: &str) -> Command {
    let mut c = Command::new(bin);
    let uid = ctx.uid;
    let gid = ctx.gid;
    let omarchy_path = std::env::var("OMARCHY_PATH")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if Path::new("/usr/share/omarchy").is_dir() {
                "/usr/share/omarchy".to_string()
            } else {
                ctx.home
                    .join(".local/share/omarchy")
                    .to_string_lossy()
                    .into_owned()
            }
        });
    let path_env = format!("/usr/local/bin:/usr/bin:/bin:{omarchy_path}/bin");
    c.env_clear()
        .env("HOME", &ctx.home)
        .env("USER", &ctx.name)
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path=/run/user/{uid}/bus"))
        .env("OMARCHY_PATH", &omarchy_path)
        .env("PATH", path_env);
    // Drop supplementary groups BEFORE setgid/setuid (Rust's .uid() runs before
    // pre_exec, which would cause setgroups to fail with EPERM if combined).
    unsafe {
        c.pre_exec(move || {
            if setgroups(0, std::ptr::null()) != 0 {
                return Err(io::Error::last_os_error());
            }
            if setgid(gid) != 0 {
                return Err(io::Error::last_os_error());
            }
            if setuid(uid) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c
}

fn enable_redmi_wmi_dyndbg() -> bool {
    if !Path::new("/sys/module/redmi_wmi").exists() {
        return false;
    }
    fs::write("/proc/dynamic_debug/control", "module redmi_wmi +p\n").is_ok()
}

fn detach_alsa_led_trigger() {
    let _ = fs::write(format!("{LED_DIR}/trigger"), "none\n");
}

struct SharedState {
    ignore_wmi_until: Option<Instant>,
    last_wmi_event: Option<(bool, Instant)>,
    last_led_val: Option<u8>,
}

fn set_led(state: &Arc<Mutex<SharedState>>, muted: bool) {
    let want = if muted { 1u8 } else { 0u8 };
    {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.last_led_val == Some(want) {
            return;
        }
        st.last_led_val = Some(want);
        st.ignore_wmi_until = Some(Instant::now() + Duration::from_millis(550));
    }
    detach_alsa_led_trigger();
    let _ = fs::write(format!("{LED_DIR}/brightness"), format!("{want}\n"));
}

fn get_pw_mic_muted(ctx: &UserInfo) -> Option<bool> {
    let out = user_cmd(ctx, "wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).contains("[MUTED]"))
}

fn sync_from_hw_key(state: Arc<Mutex<SharedState>>, want_muted: bool) {
    let now = Instant::now();
    {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = st.ignore_wmi_until {
            if now < until {
                return;
            }
        }
        if let Some((prev_m, prev_t)) = st.last_wmi_event {
            if prev_m == want_muted && now.duration_since(prev_t) < Duration::from_millis(250) {
                return;
            }
        }
        st.last_wmi_event = Some((want_muted, now));
    }

    thread::spawn(move || {
        let uid = detect_active_uid();
        let Some(ctx) = sys::lookup_user_reentrant(uid) else {
            return;
        };
        if get_pw_mic_muted(&ctx) == Some(want_muted) {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_led_val = Some(if want_muted { 1 } else { 0 });
            return;
        }
        let m = if want_muted { "1" } else { "0" };
        let ok = user_cmd(&ctx, "wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", m])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let _ = user_cmd(&ctx, "pactl")
            .args(["set-source-mute", MIC_SOURCE, m])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if ok {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_led_val = Some(if want_muted { 1 } else { 0 });
        }

        let icon = if want_muted { "microphone-muted" } else { "microphone" };
        let key = if want_muted { "audio.micMuted" } else { "audio.micOn" };
        let msg = user_cmd(&ctx, "omarchy-i18n")
            .arg(key)
            .stderr(Stdio::null())
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if want_muted { "Microphone muted".into() } else { "Microphone on".into() }
            });
        // Use .status() inside this dedicated worker thread so omarchy-osd is reaped cleanly (zero zombies).
        let _ = user_cmd(&ctx, "omarchy-osd")
            .args(["-i", icon, "-m", &msg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

fn watch_pipewire_mic(state: Arc<Mutex<SharedState>>, initial_fifo_uid: u32) {
    let mut dyndbg_ready = enable_redmi_wmi_dyndbg();
    let mut current_fifo_uid = initial_fifo_uid;
    let fifo_c = CString::new(FIFO_PATH).expect("static path");

    while !STOP.load(Ordering::SeqCst) {
        if !dyndbg_ready {
            dyndbg_ready = enable_redmi_wmi_dyndbg();
        }
        let uid = detect_active_uid();
        if uid != current_fifo_uid && Path::new(FIFO_PATH).exists() {
            if unsafe { chown(fifo_c.as_ptr(), uid, u32::MAX) } == 0 {
                current_fifo_uid = uid;
            }
        }
        if let Some(ctx) = sys::lookup_user_reentrant(uid) {
            if let Some(m) = get_pw_mic_muted(&ctx) {
                set_led(&state, m);
            }
            if let Ok(mut child) = user_cmd(&ctx, "pactl")
                .arg("subscribe")
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                PACTL_PID.store(child.id() as c_int, Ordering::SeqCst);
                if STOP.load(Ordering::SeqCst) {
                    PACTL_PID.store(-1, Ordering::SeqCst);
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                if let Some(stdout) = child.stdout.take() {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        if STOP.load(Ordering::SeqCst) {
                            break;
                        }
                        if line.contains("on source") || line.contains("on server") {
                            if let Some(m) = get_pw_mic_muted(&ctx) {
                                set_led(&state, m);
                            }
                        }
                    }
                }
                // Clear PACTL_PID BEFORE wait() so handle_stop never signals a recycled PID.
                PACTL_PID.store(-1, Ordering::SeqCst);
                reap_child(&mut child);
            }
        }
        for _ in 0..20 {
            if STOP.load(Ordering::SeqCst) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

const MSR_PL1: &str = "/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw";
const FW_PL1: &str = "/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw";
/// The processor's stock sustained limit, and the most any firmware mode asks for.
const STOCK_UW: i64 = 28_000_000;
const MAX_UW: i64 = 90_000_000;

/// The sustained processor limit for the current mode.
///
/// The firmware sets its own limit per mode (at most 45/75/75/95 W for quiet,
/// smart, turbo and extreme) and lowers it as the laptop warms up, but a second limit in the processor stays at 28 W and the
/// lowest one wins. Follow the firmware, except where battery life comes first.
fn cpu_limit_uw(mode: &str, on_ac: bool, firmware_uw: Option<i64>) -> i64 {
    let raise = match mode {
        "turbo" | "extreme" => true,
        "quiet" | "smart" => on_ac,
        _ => false,
    };
    match firmware_uw {
        Some(uw) if raise => uw.clamp(STOCK_UW, MAX_UW),
        _ => STOCK_UW,
    }
}

/// Fn+K: step through the modes this charger allows, like Xiaomi's own software.
fn mode_after(cur: &str, on_ac: bool, strong_charger: bool) -> &'static str {
    let ring: &[&'static str] = match (on_ac, strong_charger) {
        (false, _) => &["saver", "smart", "turbo"],
        (true, false) => &["quiet", "smart", "turbo"],
        (true, true) => &["quiet", "smart", "turbo", "extreme"],
    };
    let at = ring.iter().position(|m| *m == cur).map_or(0, |i| i + 1);
    ring[at % ring.len()]
}

/// redmi-ambient notices the change, shows it and moves the system profile along.
fn next_mode() {
    let node = |f: &str| sys::rd_trim(format!("{}/{f}", sys::SYS_DEV)).unwrap_or_default();
    let on_ac = sys::rd_trim(sys::AC_ONLINE).as_deref() == Some("1");
    let next = mode_after(&node("perf_mode"), on_ac, node("high_power_ac") == "1");
    let _ = sys::wr_atomic_str(sys::FN_K_PICK, next);
    if let Err(e) = sys::wr_line(format!("{}/perf_mode", sys::SYS_DEV), next) {
        eprintln!("redmi-keysd: cannot switch to {next}: {e}");
    }
}

const COOLING_HOLD: Duration = Duration::from_secs(30);
/// The processor stores limits in steps of an eighth of a watt.
const ROUNDING_UW: i64 = 500_000;
/// Still this hot after the hold: keep the lower limit.
const HOT_C: i64 = 90;

fn lowered_by_others(cur: i64, written: Option<i64>) -> bool {
    cur < STOCK_UW || written.is_some_and(|w| cur + ROUNDING_UW < w)
}

/// Back to the stock limit; also run by systemd however the service ended.
fn reset_limit() {
    if sys::rd_i64(MSR_PL1).is_some_and(|cur| cur > STOCK_UW) {
        let _ = sys::wr_line(MSR_PL1, &STOCK_UW.to_string());
    }
}

fn follow_power_limit() {
    let mut written: Option<i64> = None;
    let mut failed = false;
    let mut hold: Option<Instant> = None;
    let (mut wall, mut awake) = (SystemTime::now(), Instant::now());
    while !STOP.load(Ordering::SeqCst) {
        if let Some(cur) = sys::rd_i64(MSR_PL1) {
            // The wall clock ran ahead: back from sleep, which resets the limit.
            let slept = wall.elapsed().unwrap_or_default() > awake.elapsed() + Duration::from_secs(3);
            (wall, awake) = (SystemTime::now(), Instant::now());
            if slept {
                written = None;
            }
            // Lowered by someone else: heat protection. Leave it for a while.
            if lowered_by_others(cur, written) {
                hold.get_or_insert_with(|| Instant::now() + COOLING_HOLD);
            } else {
                hold = None;
            }
            let cooling = hold.is_some_and(|until| {
                Instant::now() < until || sys::hwmon_temps().cpu.is_some_and(|c| c >= HOT_C)
            });
            let mode = sys::rd_trim(format!("{}/perf_mode", sys::SYS_DEV)).unwrap_or_default();
            let on_ac = sys::rd_trim(sys::AC_ONLINE).as_deref() == Some("1");
            let want = cpu_limit_uw(&mode, on_ac, sys::rd_i64(FW_PL1));
            if (cur - want).abs() > ROUNDING_UW && (!cooling || want < cur) {
                match sys::wr_line(MSR_PL1, &want.to_string()) {
                    Ok(()) => {
                        written = Some(want);
                        failed = false;
                    }
                    Err(e) if !failed => {
                        eprintln!("redmi-keysd: cannot set the processor limit: {e}");
                        failed = true;
                    }
                    Err(_) => {}
                }
            }
        }
        for _ in 0..10 {
            if STOP.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    reset_limit();
}

fn reap_child(ch: &mut Child) {
    if STOP.load(Ordering::SeqCst) {
        let _ = ch.kill();
    }
    let _ = ch.wait();
}

fn emit(ui: c_int, kind: u16, code: u16, value: i32) {
    let ev = InputEvent {
        tv_sec: 0,
        tv_usec: 0,
        kind,
        code,
        value,
    };
    unsafe {
        let _ = write(
            ui,
            (&ev as *const InputEvent) as *const c_void,
            std::mem::size_of::<InputEvent>(),
        );
    }
}

fn tap(ui: c_int, key: u16, shift: bool) {
    if shift {
        emit(ui, EV_KEY, KEY_LEFTSHIFT, 1);
    }
    for v in [1, 0] {
        emit(ui, EV_KEY, key, v);
        emit(ui, EV_SYN, 0, 0);
        thread::sleep(Duration::from_millis(10));
    }
    if shift {
        emit(ui, EV_KEY, KEY_LEFTSHIFT, 0);
        emit(ui, EV_SYN, 0, 0);
    }
}

fn extract_wmi_payload(rec: &[u8]) -> Option<&str> {
    let s = std::str::from_utf8(rec).ok()?;
    if !s.contains("redmi-wmi ") {
        return None;
    }
    let idx = s.find("Unknown WMI event with payload ")?;
    let rest = &s[idx + "Unknown WMI event with payload ".len()..];
    let digits_end = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    (digits_end > 0).then_some(&rest[..digits_end])
}

fn open_kmsg() -> c_int {
    let kmsg_c = CString::new("/dev/kmsg").expect("static path");
    unsafe {
        let fd = open(kmsg_c.as_ptr(), O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        if fd >= 0 {
            let _ = lseek(fd, 0, SEEK_END);
        }
        fd
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--reset-limit") {
        return reset_limit();
    }
    install_stop_handlers();
    let _ = enable_redmi_wmi_dyndbg();
    detach_alsa_led_trigger();

    // Open /dev/uinput with O_CLOEXEC so no unprivileged child ever inherits it.
    let uinput_path = CString::new("/dev/uinput").expect("static path");
    let ui = unsafe { open(uinput_path.as_ptr(), O_WRONLY | O_NONBLOCK | O_CLOEXEC) };
    if ui < 0 {
        eprintln!("redmi-keysd: failed to open /dev/uinput: {}", io::Error::last_os_error());
        std::process::exit(1);
    }

    let setup_ok = unsafe {
        let mut ok = ioctl(ui, UI_SET_EVBIT, EV_KEY as c_int) == 0;
        for k in [KEY_PROG1, KEY_SYSRQ, KEY_LEFTSHIFT, KEY_GRAVE, KEY_102ND] {
            ok &= ioctl(ui, UI_SET_KEYBIT, k as c_int) == 0;
        }
        let mut setup = UinputSetup {
            id: InputId {
                bustype: 0x06,
                vendor: 1,
                product: 1,
                version: 1,
            },
            name: [0u8; 80],
            ff_effects_max: 0,
        };
        let label = b"Redmi settings key";
        setup.name[..label.len()].copy_from_slice(label);
        ok &= ioctl(ui, UI_DEV_SETUP, &setup as *const UinputSetup) == 0;
        ok &= ioctl(ui, UI_DEV_CREATE) == 0;
        ok
    };
    if !setup_ok {
        eprintln!("redmi-keysd: uinput setup failed: {}", io::Error::last_os_error());
        unsafe { close(ui); }
        std::process::exit(1);
    }

    // Create FIFO owned by active desktop user, opened O_CLOEXEC.
    let fifo_uid = detect_active_uid();
    let fifo_c = CString::new(FIFO_PATH).expect("static path");
    let fifo = unsafe {
        let _ = unlink(fifo_c.as_ptr());
        if mkfifo(fifo_c.as_ptr(), 0o600) != 0 {
            eprintln!("redmi-keysd: mkfifo failed: {}", io::Error::last_os_error());
            -1
        } else {
            let _ = chown(fifo_c.as_ptr(), fifo_uid, u32::MAX);
            open(fifo_c.as_ptr(), O_RDWR | O_NONBLOCK | O_CLOEXEC)
        }
    };

    let kmsg = open_kmsg();
    if kmsg < 0 {
        eprintln!("redmi-keysd: failed to open /dev/kmsg: {}", io::Error::last_os_error());
        unsafe {
            let _ = ioctl(ui, UI_DEV_DESTROY);
            close(ui);
            if fifo >= 0 { close(fifo); }
            let _ = unlink(fifo_c.as_ptr());
        }
        std::process::exit(1);
    }

    let state = Arc::new(Mutex::new(SharedState {
        ignore_wmi_until: None,
        last_wmi_event: None,
        last_led_val: None,
    }));
    let watch_state = Arc::clone(&state);
    let watcher = thread::spawn(move || watch_pipewire_mic(watch_state, fifo_uid));
    let limiter = thread::spawn(follow_power_limit);

    let mut buf = [0u8; 8192];
    let mut fbuf = [0u8; 64];
    while !STOP.load(Ordering::SeqCst) {
        let mut pfds = [
            PollFd { fd: kmsg, events: POLLIN, revents: 0 },
            PollFd { fd: fifo, events: if fifo >= 0 { POLLIN } else { 0 }, revents: 0 },
        ];
        let nfds: c_ulong = if fifo >= 0 { 2 } else { 1 };
        let rc = unsafe { poll(pfds.as_mut_ptr(), nfds, 1000) };
        if rc < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                continue;
            }
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        if rc == 0 {
            continue;
        }
        if fifo >= 0 && (pfds[1].revents & POLLIN) != 0 {
            let n = unsafe { read(fifo, fbuf.as_mut_ptr() as *mut c_void, fbuf.len()) };
            if n > 0 {
                if let Ok(s) = std::str::from_utf8(&fbuf[..n as usize]) {
                    for part in s.split('\n') {
                        match part {
                            "<" => tap(ui, KEY_102ND, false),
                            ">" => tap(ui, KEY_102ND, true),
                            "|" => tap(ui, KEY_GRAVE, false),
                            "§" => tap(ui, KEY_GRAVE, true),
                            _ => {}
                        }
                    }
                }
            }
        }
        if (pfds[0].revents & (POLLIN | POLLERR)) != 0 {
            let n = unsafe { read(kmsg, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n > 0 {
                if let Some(code) = extract_wmi_payload(&buf[..n as usize]) {
                    match code {
                        "75009" => tap(ui, KEY_PROG1, false),
                        "75777" | "10241" => next_mode(),
                        "257" => tap(ui, KEY_SYSRQ, false),
                        "8449" => sync_from_hw_key(Arc::clone(&state), true),
                        "73985" => sync_from_hw_key(Arc::clone(&state), false),
                        _ => {}
                    }
                }
            } else if n < 0 {
                let err = io::Error::last_os_error().raw_os_error();
                if err == Some(EPIPE) {
                    // Linux /dev/kmsg automatically advances the cursor past overwritten
                    // records on EPIPE; next read() returns the oldest available record.
                    continue;
                } else if (pfds[0].revents & POLLERR) != 0 {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    // Graceful teardown: reap watcher, destroy uinput device, close FDs, unlink FIFO.
    let _ = watcher.join();
    let _ = limiter.join();
    unsafe {
        if kmsg >= 0 { close(kmsg); }
        if fifo >= 0 { close(fifo); }
        let _ = unlink(fifo_c.as_ptr());
        let _ = ioctl(ui, UI_DEV_DESTROY);
        close(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_limit_follows_firmware_within_bounds() {
        let w = |n: i64| n * 1_000_000;
        assert_eq!(cpu_limit_uw("turbo", true, Some(w(55))), w(55));
        assert_eq!(cpu_limit_uw("extreme", true, Some(w(80))), w(80));
        assert_eq!(cpu_limit_uw("extreme", true, Some(w(400))), MAX_UW);
        assert_eq!(cpu_limit_uw("smart", true, Some(w(45))), w(45));
        assert_eq!(cpu_limit_uw("quiet", true, Some(w(20))), STOCK_UW);
        assert_eq!(cpu_limit_uw("smart", false, Some(w(45))), STOCK_UW);
        assert_eq!(cpu_limit_uw("saver", true, Some(w(45))), STOCK_UW);
        assert_eq!(cpu_limit_uw("turbo", true, None), STOCK_UW);
        assert!(lowered_by_others(w(20), None));
        assert!(lowered_by_others(w(40), Some(w(55))));
        assert!(lowered_by_others(STOCK_UW, Some(w(55))));
        assert!(!lowered_by_others(STOCK_UW, None));
        assert!(!lowered_by_others(w(55), Some(w(55))));
    }

    #[test]
    fn fn_k_steps_through_allowed_modes() {
        assert_eq!(mode_after("extreme", true, true), "quiet");
        assert_eq!(mode_after("turbo", true, true), "extreme");
        assert_eq!(mode_after("turbo", true, false), "quiet");
        assert_eq!(mode_after("quiet", false, false), "saver");
        assert_eq!(mode_after("saver", false, false), "smart");
    }

    #[test]
    fn parses_kmsg_wmi_payloads() {
        let line = b"7,1234,567890,-;redmi-wmi 46C93E13-EE9B-4262-8488-563BCA757FEF-0: Unknown WMI event with payload 75009\n";
        assert_eq!(extract_wmi_payload(line), Some("75009"));
        let mic_on = b"7,1235,567900,-;redmi-wmi 46C93E13-EE9B-4262-8488-563BCA757FEF-0: Unknown WMI event with payload 8449\n";
        assert_eq!(extract_wmi_payload(mic_on), Some("8449"));
        let unrelated = b"6,1236,567910,-;usb 3-7: reset full-speed USB device\n";
        assert_eq!(extract_wmi_payload(unrelated), None);
    }
}
