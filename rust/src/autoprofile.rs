//! The automatic sound profile: the mode follows the app that plays.
//!
//! redmi-ambient runs it while it is turned on. The pick lives in a runtime file beside the
//! settings, never in them, so the user's own mode is always there to go back to.
use crate::config::Config;
use crate::dolby;
use crate::json::{self, Json};
use crate::sys;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Which mode an app gets, by the name of its program or window. Everything else plays in
/// the user's own mode. That includes browsers: a tab can be a film, a song or a meeting,
/// and the sound they send does not say which.
pub const APPS: [(&str, &[&str]); 4] = [
    ("voice", &[
        "discord", "element", "element-desktop", "legcord", "linphone", "mumble", "signal",
        "signal-desktop", "skypeforlinux", "slack", "teams", "teams-for-linux", "teamspeak",
        "teamspeak3", "ts3client_linux_amd64", "vesktop", "webcord", "webex", "zoom", "zoom.us",
    ]),
    ("movie", &[
        "celluloid", "clapper", "dragon", "freetube", "haruna", "jellyfin-desktop",
        "jellyfinmediaplayer", "kodi", "kodi.bin", "mplayer", "mpv", "plex", "showtime",
        "smplayer", "stremio", "totem", "vlc",
    ]),
    ("music", &[
        "amarok", "amberol", "audacious", "cider", "clementine", "cmus", "deadbeef", "elisa",
        "feishin", "gapless", "gnome-music", "lollypop", "mpd", "ncspot", "pear-desktop",
        "plexamp", "quodlibet", "rhythmbox", "spotify", "spotify_player", "spotifyd",
        "strawberry", "supersonic", "tauon", "tidal-hifi", "youtube-music",
    ]),
    ("game", &[
        "0ad", "cemu", "dolphin-emu", "duckstation-qt", "eden", "gamescope", "gzdoom", "luanti",
        "melonds", "mgba-qt", "minecraft", "osu!", "pcsx2-qt", "ppssppqt", "ppssppsdl",
        "retroarch", "rpcs3", "ryujinx", "supertuxkart",
    ]),
];

/// An app must have played this long before it counts: longer than any notification.
const SETTLE: Duration = Duration::from_secs(3);

/// Written for "the user's own mode": as the table says, or picked by hand.
const OWN: &str = "own";

fn note() -> PathBuf {
    sys::runtime_dir().join("redmi-audio.auto")
}

/// Touched at every pick by hand.
fn hand() -> PathBuf {
    sys::runtime_dir().join("redmi-audio.hand")
}

/// Mode and app of the last pick.
fn read_note() -> Option<(String, String)> {
    let text = fs::read_to_string(note()).ok()?;
    let (mode, app) = text.trim_end().split_once('\n')?;
    Some((mode.into(), app.into()))
}

fn write_note(mode: &str, app: &str) {
    let _ = sys::wr_atomic_str(note(), &format!("{mode}\n{app}\n"));
}

/// The mode picked for the app that plays; None = the user's own.
pub fn picked() -> Option<&'static str> {
    let (mode, _) = read_note()?;
    APPS.iter().map(|(m, _)| *m).find(|m| *m == mode)
}

/// The user picked a mode by hand: it stays until another app plays. Called with the
/// settings locked, like everything that writes the note.
pub fn hold() {
    let _ = sys::wr_atomic_str(hand(), ""); // for an app that has only just started
    if let Some((_, app)) = read_note() {
        write_note(OWN, &app);
    }
}

/// Start over, when it is turned on or off.
pub fn forget() {
    let _ = fs::remove_file(note());
}

#[derive(Debug, Clone, PartialEq)]
struct App {
    name: String,
    /// None = the user's own.
    mode: Option<&'static str>,
    focused: bool,
}

struct Window {
    pid: i64,
    class: String,
    focused: bool,
}

/// "org.videolan.VLC" and "/usr/bin/vlc" are both "vlc".
pub fn short(name: &str) -> String {
    let name = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let dots = name.matches('.').count();
    if dots >= 2 { name.rsplit('.').next().unwrap_or("").into() } else { name }
}

fn mode_for(names: &[String], game: bool) -> Option<&'static str> {
    let listed = APPS.iter().find(|(_, apps)| names.iter().any(|n| apps.contains(&n.as_str())));
    let game = game || names.iter().any(|n| {
        n.starts_with("steam_app_") || n.starts_with("minecraft") || n.ends_with(".exe")
    });
    listed.map(|(m, _)| *m).or(game.then_some("game"))
}

/// The apps that play now, oldest first. `parents` lists a process and those it came from,
/// `started_as_game` knows Steam's games.
fn playing(
    streams: &Json,
    windows: &[Window],
    parents: impl Fn(i64) -> Vec<i64>,
    started_as_game: impl Fn(i64) -> bool,
) -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for s in streams.as_arr().unwrap_or_default() {
        let is = |k: &str| s.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        let prop = |k: &str| s.get("properties")?.get(k)?.as_str();
        let role = prop("media.role").unwrap_or("").to_lowercase();
        if is("corked")
            || is("mute")
            || matches!(role.as_str(), "event" | "notification")
            || prop("node.name") == Some(dolby::TUNING_OUT)
        {
            continue;
        }
        let binary = prop("application.process.binary").map(short);
        let title = prop("application.name").map(short);
        let Some(name) = binary.clone().or(title.clone()) else { continue };
        let pid = prop("application.process.id").and_then(|p| p.parse().ok()).unwrap_or(0);
        let family = parents(pid);
        // The window tells what is behind a general program such as electron or java.
        let own: Vec<&Window> = windows
            .iter()
            .filter(|w| family.contains(&w.pid) || short(&w.class) == name)
            .collect();
        let mut names = vec![name.clone()];
        names.extend(title);
        names.extend(own.iter().map(|w| short(&w.class)));
        let app = App {
            mode: mode_for(&names, started_as_game(pid)),
            focused: own.iter().any(|w| w.focused),
            name: names.iter().find(|n| mode_for(&[n.to_string()], false).is_some()).cloned().unwrap_or(name),
        };
        if !out.iter().any(|a| a.name == app.name) {
            out.push(app);
        }
    }
    out
}

/// Which of them the sound is set for: the one in front, else the one it was set for
/// already, else the one that has played longest.
fn choose<'a>(apps: &'a [App], current: Option<&str>) -> Option<&'a App> {
    apps.iter()
        .find(|a| a.focused)
        .or_else(|| apps.iter().find(|a| Some(a.name.as_str()) == current))
        .or_else(|| apps.first())
}

/// Lets an app through once it has been the choice for SETTLE without a break.
#[derive(Default)]
struct Settling(Option<(App, Instant)>);

impl Settling {
    fn settled(&mut self, app: Option<&App>, current: Option<&str>, now: Instant) -> Option<App> {
        let app = app.filter(|a| Some(a.name.as_str()) != current);
        let Some(app) = app else {
            self.0 = None;
            return None;
        };
        match &self.0 {
            Some((a, since)) if a.name == app.name => {
                (now.duration_since(*since) >= SETTLE).then(|| app.clone())
            }
            _ => {
                self.0 = Some((app.clone(), now));
                None
            }
        }
    }
}

fn parents(pid: i64) -> Vec<i64> {
    let up = |pid: &i64| {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let ppid = stat.rsplit(')').next()?.split_whitespace().nth(1)?.parse().ok()?;
        (ppid > 1).then_some(ppid)
    };
    std::iter::successors((pid > 1).then_some(pid), up).take(16).collect()
}

fn started_as_game(pid: i64) -> bool {
    fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
        env.split(|b| *b == 0).any(|v| {
            let id = v.strip_prefix(b"SteamAppId=").or(v.strip_prefix(b"SteamGameId="));
            id.is_some_and(|id| !id.is_empty() && id != b"0")
        })
    })
}

fn windows() -> Vec<Window> {
    let clients = sys::hypr_socket_path(".socket.sock")
        .and_then(|s| sys::unix_ipc(&s, "j/clients"))
        .and_then(|t| json::parse(&t));
    let list = clients.as_ref().and_then(|j| j.as_arr()).unwrap_or_default();
    list.iter()
        .filter_map(|w| {
            Some(Window {
                pid: w.get("pid")?.as_i64()?,
                class: w.get("class")?.as_str()?.into(),
                focused: w.get("focusHistoryID").and_then(|v| v.as_i64()) == Some(0),
            })
        })
        .collect()
}

/// Set the sound for this app, unless it was turned off meanwhile. A mode picked by hand
/// since the app started playing stays.
fn switch_to(app: &App, playing_for: Duration) {
    {
        let Ok(_lock) = Config::lock() else { return };
        if !Config::load().audio_auto {
            return;
        }
        let by_hand = fs::metadata(hand()).and_then(|m| m.modified()).ok();
        let by_hand = by_hand.and_then(|t| t.elapsed().ok()).is_some_and(|ago| ago < playing_for);
        write_note(app.mode.filter(|_| !by_hand).unwrap_or(OWN), &app.name);
    }
    let apply = || dolby::lock().and_then(|_lock| dolby::apply());
    if !apply().unwrap_or(true) {
        // It is starting, perhaps with what the settings said a moment ago.
        std::thread::sleep(Duration::from_millis(1500));
        let _ = apply();
    }
}

/// One look at what plays. True if it should be repeated soon: an app is settling, or
/// several play and the focus decides.
#[derive(Default)]
pub struct AutoProfile(Settling);

impl AutoProfile {
    pub fn step(&mut self, streams: &Json) -> bool {
        let current = read_note().map(|(_, app)| app);
        let apps = playing(streams, &windows(), parents, started_as_game);
        let choice = choose(&apps, current.as_deref());
        if let Some(app) = self.0.settled(choice, current.as_deref(), Instant::now()) {
            let since = self.0 .0.as_ref().map_or(SETTLE, |(_, since)| since.elapsed());
            switch_to(&app, since);
        }
        self.0 .0.is_some() || apps.len() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(binary: &str, pid: i64, more: &str) -> String {
        format!(
            r#"{{"index":1,"corked":false,"mute":false,"properties":{{"application.process.binary":"{binary}","application.process.id":"{pid}"{more}}}}}"#
        )
    }

    fn apps(streams: &[String], windows: &[Window]) -> Vec<App> {
        let j = json::parse(&format!("[{}]", streams.join(","))).unwrap();
        // Process 20 was started by 10; 77 by Steam.
        playing(&j, windows, |p| if p == 20 { vec![20, 10] } else { vec![p] }, |p| p == 77)
    }

    fn mode(binary: &str) -> Option<&'static str> {
        apps(&[stream(binary, 5, "")], &[])[0].mode
    }

    #[test]
    fn the_table_names_real_modes_and_no_app_twice() {
        let mut all: Vec<&str> = APPS.iter().flat_map(|(_, a)| a.iter().copied()).collect();
        assert!(APPS.iter().all(|(m, _)| dolby::MODES.contains(m)));
        assert!(all.iter().all(|a| *a == short(a)));
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
    }

    #[test]
    fn apps_get_their_mode_and_browsers_the_users_own() {
        assert_eq!(mode("mpv"), Some("movie"));
        assert_eq!(mode("Spotify"), Some("music"));
        assert_eq!(mode("Hades.exe"), Some("game"));
        assert_eq!(mode("zoom.us"), Some("voice"));
        for own in ["chrome", "chromium", "firefox", "steam", "obs"] {
            assert_eq!(mode(own), None, "{own}");
        }
        assert_eq!(apps(&[stream("hades", 77, "")], &[])[0].mode, Some("game"));
        // A video player started from Steam is still a video player.
        assert_eq!(apps(&[stream("mpv", 77, "")], &[])[0].mode, Some("movie"));
    }

    #[test]
    fn the_window_tells_what_electron_and_java_are() {
        let win = |pid, class: &str| Window { pid, class: class.into(), focused: true };
        let a = apps(&[stream("electron", 20, "")], &[win(10, "vesktop")]);
        assert_eq!((a[0].name.as_str(), a[0].mode, a[0].focused), ("vesktop", Some("voice"), true));
        let a = apps(&[stream("java", 5, "")], &[win(5, "Minecraft 1.21")]);
        assert_eq!(a[0].mode, Some("game"));
        let a = apps(&[stream("vlc", 5, "")], &[win(9, "org.videolan.VLC")]);
        assert!(a[0].focused);
    }

    #[test]
    fn silent_muted_and_notification_streams_do_not_count() {
        let quiet = stream("mpv", 5, "").replace(r#""corked":false"#, r#""corked":true"#);
        let muted = stream("mpv", 5, "").replace(r#""mute":false"#, r#""mute":true"#);
        let ping = stream("mpv", 5, r#","media.role":"Notification""#);
        let ours = stream("mpv", 5, &format!(r#","node.name":"{}""#, dolby::TUNING_OUT));
        assert!(apps(&[quiet, muted, ping, ours], &[]).is_empty());
    }

    #[test]
    fn the_app_in_front_wins_then_the_current_one() {
        let app = |name: &str, focused| App { name: name.into(), mode: None, focused };
        let both = [app("game", false), app("spotify", false)];
        assert_eq!(choose(&both, Some("spotify")).unwrap().name, "spotify");
        assert_eq!(choose(&both, None).unwrap().name, "game");
        let front = [app("game", true), app("spotify", false)];
        assert_eq!(choose(&front, Some("spotify")).unwrap().name, "game");
        assert!(choose(&[], Some("spotify")).is_none());
    }

    #[test]
    fn a_short_sound_changes_nothing() {
        let app = |name: &str| App { name: name.into(), mode: None, focused: false };
        let (mut s, t) = (Settling::default(), Instant::now());
        let at = |ms| t + Duration::from_millis(ms);
        assert_eq!(s.settled(Some(&app("ping")), Some("mpv"), at(0)), None);
        assert_eq!(s.settled(Some(&app("mpv")), Some("mpv"), at(2000)), None);
        // The count starts over.
        assert_eq!(s.settled(Some(&app("ping")), Some("mpv"), at(2500)), None);
        assert_eq!(s.settled(Some(&app("ping")), Some("mpv"), at(4000)), None);
        assert_eq!(s.settled(None, Some("mpv"), at(4500)), None);
        assert_eq!(s.settled(Some(&app("vlc")), Some("mpv"), at(5000)), None);
        assert_eq!(s.settled(Some(&app("vlc")), Some("mpv"), at(8000)), Some(app("vlc")));
    }
}
