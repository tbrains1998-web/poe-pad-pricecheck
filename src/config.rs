//! Data folder + config.json (owner: shell builder).
//!
//! The file is plain JSON. JSON has no comments, so the help text lives in "_help_*" keys (ignored on load).
//! The trigger key is stored by name ("hotkey": "F13"); a raw "hotkey_vk" number is still accepted.

use crate::pad::PadConfig;
use crate::types::{Config, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Where config.json, the log and captures live.
/// POEPC_DATA_DIR env var (for agent checks; the tool shell redirects LOCALAPPDATA writes) ->
/// %LOCALAPPDATA%\PoePadPriceCheck -> folder of the exe.
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("POEPC_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("PoePadPriceCheck");
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path(dir: &Path) -> PathBuf {
    dir.join("config.json")
}

/// Key names for the "hotkey" setting: (name as written to the file, virtual-key code).
/// Only keys that are safe to take while the game runs (no letters/digits: those would block typing).
const NAMED_KEYS: &[(&str, u32)] = &[
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("Page Up", 0x21),
    ("Page Down", 0x22),
    ("Pause", 0x13),
    ("Scroll Lock", 0x91),
    ("Numpad 0", 0x60),
    ("Numpad 1", 0x61),
    ("Numpad 2", 0x62),
    ("Numpad 3", 0x63),
    ("Numpad 4", 0x64),
    ("Numpad 5", 0x65),
    ("Numpad 6", 0x66),
    ("Numpad 7", 0x67),
    ("Numpad 8", 0x68),
    ("Numpad 9", 0x69),
    ("Numpad *", 0x6A),
    ("Numpad +", 0x6B),
    ("Numpad -", 0x6D),
    ("Numpad .", 0x6E),
    ("Numpad /", 0x6F),
];

/// Extra spellings people may type.
const ALIASES: &[(&str, u32)] = &[("ins", 0x2D), ("del", 0x2E), ("pgup", 0x21), ("pgdn", 0x22), ("pagedn", 0x22), ("scrolllock", 0x91), ("break", 0x13)];

fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '_').flat_map(char::to_lowercase).collect::<String>().replace("numpad", "num")
}

/// "F13", "insert", "Numpad /", "num/" ... -> virtual-key code. Case and spaces do not matter.
pub fn key_from_name(name: &str) -> Option<u32> {
    let n = norm(name);
    if let Some(num) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
        return (1..=24).contains(&num).then(|| 0x70 + num - 1);
    }
    NAMED_KEYS.iter().chain(ALIASES).find(|(k, _)| norm(k) == n).map(|&(_, vk)| vk)
}

/// Virtual-key code -> name as written to the file. None for keys without a name.
pub fn key_name(vk: u32) -> Option<String> {
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x70 + 1));
    }
    NAMED_KEYS.iter().find(|&&(_, v)| v == vk).map(|(k, _)| k.to_string())
}

fn help() -> Value {
    json!([
        "Settings for PoE Pad Price Check. Quit the app (tray icon) and start it again after editing.",
        "pad_enabled: true = hold a controller button to price check. pad_button: B (default), A, X, Y, LB, RB,",
        "  BACK, START, LS, RS, DPAD_UP, DPAD_DOWN, DPAD_LEFT, DPAD_RIGHT. pad_hold_ms: how long to hold (500 = half a second).",
        "hotkey: second way, a keyboard key (for example from a Steam grip). F13 (default), F14..F24, Insert, Delete, Home, End,",
        "  Page Up, Page Down, Pause, Scroll Lock, Numpad 0..9, Numpad /, Numpad *, Numpad -, Numpad +, Numpad .",
        "league: null = use the league picked in the rare window (League button), else find the current league by itself;",
        "  a name like \"Hardcore Covens\" here always wins over the picked league.",
        "popup_seconds: how long the price box stays on screen.",
        "debug_save_captures: true = save the last item picture + read text (for bug reports). Tray menu can switch it.",
        "interactive_window: true = a rare item opens a window you drive with the controller (filters, search again, sort);",
        "  false = rares get the small price box like every other item."
    ])
}

/// The JSON text written to config.json.
fn to_file_text(c: &Config) -> Result<String> {
    let mut m = Map::new();
    m.insert("_help".into(), help());
    match key_name(c.hotkey_vk) {
        Some(name) => {
            m.insert("hotkey".into(), Value::String(name));
        }
        None => {
            m.insert("hotkey_vk".into(), json!(c.hotkey_vk));
        }
    }
    m.insert("league".into(), json!(c.league));
    // last_league lives in state.json, so the app never has to rewrite the user's config.json
    m.insert("popup_seconds".into(), json!(c.popup_seconds));
    m.insert("debug_save_captures".into(), json!(c.debug_save_captures));
    m.insert("interactive_window".into(), json!(c.interactive_window));
    // shortcut: pad settings are not in types::Config (foundation file), so a new file always gets the defaults
    let p = PadConfig::default();
    m.insert("pad_enabled".into(), json!(p.enabled));
    m.insert("pad_button".into(), json!(p.button_name));
    m.insert("pad_hold_ms".into(), json!(p.hold_ms));
    Ok(serde_json::to_string_pretty(&Value::Object(m))?)
}

const PAD_HOLD_MS: std::ops::RangeInclusive<u32> = 100..=5000;

/// Pad settings from config.json text. Missing keys = defaults; a bad value falls back to its default and comes
/// back as a warning (the file itself is never changed).
fn pad_from_text(text: &str) -> (PadConfig, Vec<String>) {
    let mut p = PadConfig::default();
    let mut warn = Vec::new();
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(text) else { return (p, warn) };
    match m.get("pad_enabled") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(b)) => p.enabled = *b,
        Some(o) => warn.push(format!("pad_enabled should be true or false, not {o}")),
    }
    match m.get("pad_button") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => match crate::pad::button_from_name(s) {
            Some(b) => (p.button, p.button_name) = (b, s.trim().to_string()),
            None => warn.push(format!("pad_button \"{s}\" is not a known button; using B")),
        },
        Some(o) => warn.push(format!("pad_button should be a button name in quotes, not {o}")),
    }
    match m.get("pad_hold_ms") {
        None | Some(Value::Null) => {}
        Some(v) => match v.as_u64() {
            Some(n) => {
                let c = (n.min(u32::MAX as u64) as u32).clamp(*PAD_HOLD_MS.start(), *PAD_HOLD_MS.end());
                if c as u64 != n {
                    warn.push(format!("pad_hold_ms {n} is out of range; using {c}"));
                }
                p.hold_ms = c;
            }
            None => warn.push(format!("pad_hold_ms should be a whole number like 500, not {v}")),
        },
    }
    (p, warn)
}

/// Pad settings from config.json. Missing or broken file = defaults (Config::load already logged why).
pub fn load_pad(dir: &Path) -> PadConfig {
    let FileState::Good(..) = read_file(dir) else { return PadConfig::default() };
    let Ok(text) = std::fs::read(config_path(dir)).map_err(|e| e.to_string()).and_then(|b| decode_text(&b)) else { return PadConfig::default() };
    let (p, warn) = pad_from_text(&text);
    for w in warn {
        crate::log::write(format!("config.json: {w}"));
    }
    p
}

/// Parse config.json text. Err = not valid JSON / wrong value types. A bad key name falls back to the
/// "hotkey_vk" number or the default and comes back as a warning.
fn from_file_text(text: &str) -> std::result::Result<(Config, Option<String>), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut c: Config = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
    let mut warn = None;
    match v.get("hotkey") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => match key_from_name(s) {
            Some(vk) => c.hotkey_vk = vk,
            None => warn = Some(format!("hotkey \"{s}\" is not a known key name; using {}", key_name(c.hotkey_vk).unwrap_or_else(|| format!("vk 0x{:X}", c.hotkey_vk)))),
        },
        Some(other) => warn = Some(format!("hotkey should be a key name in quotes, not {other}")),
    }
    if c.hotkey_vk == 0 || c.hotkey_vk > 0xFE {
        warn = Some(format!("hotkey code {} is not valid; using F13", c.hotkey_vk));
        c.hotkey_vk = Config::default().hotkey_vk;
    }
    if c.popup_seconds == 0 {
        c.popup_seconds = 1;
    }
    // B37: "" or spaces = no override (find the league by itself)
    c.league = c.league.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
    Ok((c, warn))
}

/// App-written state (`state.json`), kept apart from the user's config.json.
pub fn state_path(dir: &Path) -> PathBuf {
    dir.join("state.json")
}

/// Bytes of a text file -> text. UTF-8 (with or without BOM) and UTF-16 LE/BE with BOM (Notepad "Unicode").
fn decode_text(b: &[u8]) -> std::result::Result<String, String> {
    let utf16 = |be: bool| {
        let units: Vec<u16> = b[2..].chunks_exact(2).map(|c| if be { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) }).collect();
        String::from_utf16(&units).map_err(|_| "not valid UTF-16 text".to_string())
    };
    match b {
        [0xFF, 0xFE, ..] => utf16(false),
        [0xFE, 0xFF, ..] => utf16(true),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8(rest.to_vec()).map_err(|_| "not valid UTF-8 text".to_string()),
        _ => String::from_utf8(b.to_vec()).map_err(|_| "not valid UTF-8 text (save it as UTF-8)".to_string()),
    }
}

/// What reading config.json gave.
enum FileState {
    Missing,
    Good(Config, Option<String>),
    /// Exists but could not be read or parsed (bad JSON, odd encoding, locked). Never overwrite it.
    Broken(String),
}

fn read_file(dir: &Path) -> FileState {
    match std::fs::read(config_path(dir)) {
        Ok(b) => match decode_text(&b).and_then(|t| from_file_text(&t)) {
            Ok((c, w)) => FileState::Good(c, w),
            Err(e) => FileState::Broken(e),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Missing,
        Err(e) => FileState::Broken(format!("could not read it: {e}")),
    }
}

/// Last auto-detected league from state.json. None if missing or unreadable.
pub fn load_last_league(dir: &Path) -> Option<String> {
    let b = std::fs::read(state_path(dir)).ok()?;
    let v: Value = serde_json::from_str(&decode_text(&b).ok()?).ok()?;
    v.get("last_league")?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Remember the auto-detected league in state.json (config.json is never touched).
pub fn save_last_league(dir: &Path, league: &str) -> Result<()> {
    update_state(dir, "last_league", json!(league))
}

/// v2: league picked with the rare window League button (state.json "league_pick"). None = not picked.
/// Used instead of the auto league while it is in the trade league list; the config "league" override still wins.
pub fn load_league_pick(dir: &Path) -> Option<String> {
    let v: Value = serde_json::from_str(&decode_text(&std::fs::read(state_path(dir)).ok()?).ok()?).ok()?;
    v.get("league_pick")?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// v2: remember the picked league in state.json.
pub fn save_league_pick(dir: &Path, league: &str) -> Result<()> {
    update_state(dir, "league_pick", json!(league))
}

/// v2: last listing sort of the rare window ("cheapest" default). Missing / unreadable -> Cheapest.
pub fn load_sort(dir: &Path) -> crate::v2types::Sort {
    let read = || -> Option<crate::v2types::Sort> {
        let v: Value = serde_json::from_str(&decode_text(&std::fs::read(state_path(dir)).ok()?).ok()?).ok()?;
        crate::v2types::Sort::from_name(v.get("sort")?.as_str()?)
    };
    read().unwrap_or_default()
}

/// v2: remember the rare window sort in state.json.
pub fn save_sort(dir: &Path, sort: crate::v2types::Sort) -> Result<()> {
    update_state(dir, "sort", json!(sort.name()))
}

/// Set one key in state.json, keeping the others (an unreadable file starts fresh: it is app-written state).
/// integration-4: the worker and the UI thread both call this; one at a time, and written to a temp file that
/// replaces state.json, so a reader never sees a half-written file (which would start fresh and drop keys).
fn update_state(dir: &Path, key: &str, value: Value) -> Result<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    std::fs::create_dir_all(dir)?;
    let mut v = std::fs::read(state_path(dir))
        .ok()
        .and_then(|b| decode_text(&b).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    v[key] = value;
    let tmp = state_path(dir).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&v)?)?;
    if let Err(e) = std::fs::rename(&tmp, state_path(dir)) {
        // B52: another program holds state.json open without share-delete; a direct write still works
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            crate::log::write(format!("state.json: replace failed ({e}), writing it directly"));
        }
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(state_path(dir), serde_json::to_string_pretty(&v)?)?;
    }
    Ok(())
}

impl Config {
    /// Read config.json (+ last_league from state.json). Missing -> defaults (and write them so the user can
    /// edit). Broken / unreadable -> defaults, the user's file is left untouched and the problem is logged.
    pub fn load(dir: &Path) -> Config {
        let mut c = match read_file(dir) {
            FileState::Good(c, warn) => {
                if let Some(w) = warn {
                    crate::log::write(format!("config.json: {w}"));
                }
                c
            }
            FileState::Broken(e) => {
                crate::log::write(format!("config.json is not valid ({e}); using defaults, file left as is"));
                Config::default()
            }
            FileState::Missing => {
                let c = Config::default();
                if let Err(e) = c.save(dir) {
                    crate::log::write(format!("could not write default config: {e}"));
                }
                c
            }
        };
        // an old config.json may still hold last_league: used only until state.json exists
        if let Some(l) = load_last_league(dir) {
            c.last_league = Some(l);
        }
        c
    }

    /// Set one key in config.json and write it back. Only that key changes: every other key keeps the user's
    /// own value (unknown hotkey names, extra keys). A broken or unreadable file is NOT written (Err).
    /// Missing file -> the defaults with this key set.
    /// shortcut: serde_json has no preserve_order feature here, so keys come back in A-Z order; enable it if order matters.
    pub fn update_file_key(dir: &Path, key: &str, value: Value) -> Result<()> {
        let text = match read_file(dir) {
            FileState::Good(..) => decode_text(&std::fs::read(config_path(dir))?).map_err(crate::types::AppError::Other)?,
            FileState::Missing => to_file_text(&Config::default())?,
            FileState::Broken(e) => return Err(crate::types::AppError::Other(format!("config.json not changed, it has a mistake ({e})"))),
        };
        let mut v: Value = serde_json::from_str(&text)?;
        let Some(m) = v.as_object_mut() else {
            return Err(crate::types::AppError::Other("config.json not changed, it is not a JSON object".into()));
        };
        m.insert(key.to_string(), value);
        std::fs::create_dir_all(dir)?;
        std::fs::write(config_path(dir), serde_json::to_string_pretty(&v)?)?;
        Ok(())
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        std::fs::write(config_path(dir), to_file_text(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// B52: state.json held open without share-delete (antivirus, sync tool) still gets the new value.
    #[test]
    fn state_saved_when_file_held_open() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("poepc-state-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        save_sort(&dir, crate::v2types::Sort::Cheapest).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE: rename over it fails
        let held = std::fs::OpenOptions::new().read(true).share_mode(3).open(state_path(&dir)).unwrap();
        save_sort(&dir, crate::v2types::Sort::Newest).expect("falls back to a direct write");
        assert_eq!(load_sort(&dir), crate::v2types::Sort::Newest);
        assert!(!state_path(&dir).with_extension("json.tmp").exists(), "temp file left behind");
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn key_names_both_ways() {
        assert_eq!(key_from_name("F13"), Some(0x7C));
        assert_eq!(key_from_name("f24"), Some(0x87));
        assert_eq!(key_from_name("F25"), None);
        assert_eq!(key_from_name("insert"), Some(0x2D));
        assert_eq!(key_from_name("Numpad /"), Some(0x6F));
        assert_eq!(key_from_name("num/"), Some(0x6F));
        assert_eq!(key_from_name("NUMPAD_5"), Some(0x65));
        assert_eq!(key_from_name("PgDn"), Some(0x22));
        assert_eq!(key_from_name(""), None);
        assert_eq!(key_from_name("A"), None);
        for &(name, vk) in NAMED_KEYS {
            assert_eq!(key_from_name(name), Some(vk), "{name}");
            assert_eq!(key_name(vk).as_deref(), Some(name));
        }
        assert_eq!(key_name(0x7C).as_deref(), Some("F13"));
        assert_eq!(key_name(0x41), None);
    }

    #[test]
    fn round_trip_and_defaults() {
        let c = Config { league: Some("Hardcore Covens".into()), hotkey_vk: 0x6F, popup_seconds: 9, ..Config::default() };
        let text = to_file_text(&c).unwrap();
        assert!(text.contains("\"hotkey\": \"Numpad /\"") && text.contains("_help"), "{text}");
        assert_eq!(from_file_text(&text).unwrap().0, c);
        // empty object = all defaults
        assert_eq!(from_file_text("{}").unwrap().0, Config::default());
        // unnamed key keeps the number
        let odd = Config { hotkey_vk: 0x41, ..Config::default() };
        assert_eq!(from_file_text(&to_file_text(&odd).unwrap()).unwrap().0, odd);
    }

    #[test]
    fn bad_values() {
        let (c, w) = from_file_text(r#"{"hotkey": "Banana"}"#).unwrap();
        assert_eq!(c.hotkey_vk, 0x7C);
        assert!(w.unwrap().contains("Banana"));
        let (c, _) = from_file_text(r#"{"hotkey": "Banana", "hotkey_vk": 45}"#).unwrap();
        assert_eq!(c.hotkey_vk, 0x2D);
        let (c, w) = from_file_text(r#"{"hotkey_vk": 0}"#).unwrap();
        assert_eq!(c.hotkey_vk, 0x7C);
        assert!(w.is_some());
        assert!(from_file_text(r#"{"hotkey": 5}"#).unwrap().1.is_some());
        assert_eq!(from_file_text(r#"{"popup_seconds": 0}"#).unwrap().0.popup_seconds, 1);
        assert!(from_file_text("not json").is_err());
        assert!(from_file_text(r#"{"popup_seconds": "six"}"#).is_err());
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poepc-cfg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    // B8: a broken hand-edited config.json must never be overwritten by the app
    #[test]
    fn broken_config_is_never_overwritten() {
        let d = tmp("broken");
        let bad = "{ \"hotkey\": \"Insert\", \"league\": Covens, }";
        std::fs::write(config_path(&d), bad).unwrap();
        assert_eq!(Config::load(&d), Config::default());
        save_last_league(&d, "Covens").unwrap();
        assert!(Config::update_file_key(&d, "debug_save_captures", json!(true)).is_err());
        assert_eq!(std::fs::read_to_string(config_path(&d)).unwrap(), bad);
        assert_eq!(Config::load(&d).last_league.as_deref(), Some("Covens"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn last_league_lives_in_state_file() {
        let d = tmp("state");
        // old config.json with last_league: still read until state.json exists
        std::fs::write(config_path(&d), r#"{"hotkey": "F14", "last_league": "Old"}"#).unwrap();
        assert_eq!(Config::load(&d).last_league.as_deref(), Some("Old"));
        save_last_league(&d, "Covens").unwrap();
        let c = Config::load(&d);
        assert_eq!((c.last_league.as_deref(), c.hotkey_vk), (Some("Covens"), 0x7D));
        // toggling a flag keeps the user's file as is (B38: the old last_league key too) and never writes the new league there
        Config::update_file_key(&d, "debug_save_captures", json!(true)).unwrap();
        let text = std::fs::read_to_string(config_path(&d)).unwrap();
        assert!(!text.contains("Covens") && text.contains("F14"), "{text}");
        let c = Config::load(&d);
        assert!(c.debug_save_captures);
        assert_eq!(c.last_league.as_deref(), Some("Covens"), "state.json wins");
        let _ = std::fs::remove_dir_all(&d);
    }

    // B17: Notepad "Unicode" (UTF-16 with BOM) is read; unreadable bytes keep the file as is
    #[test]
    fn utf16_and_bad_bytes() {
        let d = tmp("enc");
        let text = r#"{"hotkey": "Numpad /"}"#;
        let mut le = vec![0xFF, 0xFE];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(config_path(&d), &le).unwrap();
        assert_eq!(Config::load(&d).hotkey_vk, 0x6F);
        let mut be = vec![0xFE, 0xFF];
        be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        std::fs::write(config_path(&d), &be).unwrap();
        assert_eq!(Config::load(&d).hotkey_vk, 0x6F);
        let mut bom8 = vec![0xEF, 0xBB, 0xBF];
        bom8.extend(text.bytes());
        std::fs::write(config_path(&d), &bom8).unwrap();
        assert_eq!(Config::load(&d).hotkey_vk, 0x6F);
        let junk = [b'{', 0xC3, 0x28, b'}'];
        std::fs::write(config_path(&d), junk).unwrap();
        assert_eq!(Config::load(&d), Config::default());
        assert_eq!(std::fs::read(config_path(&d)).unwrap(), junk);
        // missing -> defaults written
        std::fs::remove_file(config_path(&d)).unwrap();
        Config::load(&d);
        assert!(config_path(&d).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    // B17: a file that exists but cannot be read (here: a folder in its place, like a locked file) is not replaced
    #[test]
    fn unreadable_config_not_replaced() {
        let d = tmp("locked");
        std::fs::create_dir_all(config_path(&d)).unwrap();
        assert_eq!(Config::load(&d), Config::default());
        assert!(config_path(&d).is_dir());
        assert!(Config::update_file_key(&d, "x", json!(1)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    // B38: the tray toggle changes only its own key; unknown key names and extra keys stay as the user wrote them
    #[test]
    fn toggle_keeps_other_keys() {
        let d = tmp("toggle");
        std::fs::write(config_path(&d), r#"{"hotkey": "NumpadDivide", "my_note": "keep me", "league": "", "popup_seconds": 9}"#).unwrap();
        Config::update_file_key(&d, "debug_save_captures", json!(true)).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(config_path(&d)).unwrap()).unwrap();
        assert_eq!(v, json!({"hotkey": "NumpadDivide", "my_note": "keep me", "league": "", "popup_seconds": 9, "debug_save_captures": true}));
        // missing file: defaults + the key
        std::fs::remove_file(config_path(&d)).unwrap();
        Config::update_file_key(&d, "debug_save_captures", json!(true)).unwrap();
        let c = Config::load(&d);
        assert!(c.debug_save_captures);
        assert_eq!(c.hotkey_vk, Config::default().hotkey_vk);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pad_settings() {
        assert_eq!(pad_from_text("{}"), (PadConfig::default(), vec![]));
        let d = PadConfig::default();
        assert_eq!((d.enabled, d.button_name.as_str(), d.button, d.hold_ms), (true, "B", 1, 500));
        let (p, w) = pad_from_text(r#"{"pad_enabled": false, "pad_button": "lb", "pad_hold_ms": 800}"#);
        assert!(w.is_empty());
        assert_eq!((p.enabled, p.button_name.as_str(), p.button, p.hold_ms), (false, "lb", 9, 800));
        // bad values: default + warning
        let (p, w) = pad_from_text(r#"{"pad_enabled": "yes", "pad_button": "Banana", "pad_hold_ms": "long"}"#);
        assert_eq!(p, PadConfig::default());
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w[1].contains("Banana"));
        assert_eq!(pad_from_text(r#"{"pad_hold_ms": 0}"#).0.hold_ms, 100);
        assert_eq!(pad_from_text(r#"{"pad_hold_ms": 99999}"#).0.hold_ms, 5000);
        assert_eq!(pad_from_text(r#"{"pad_hold_ms": -5}"#).0.hold_ms, 500);
        // a new config file has the pad keys with the defaults
        let text = to_file_text(&Config::default()).unwrap();
        assert!(text.contains("\"pad_button\": \"B\"") && text.contains("\"pad_hold_ms\": 500") && text.contains("\"pad_enabled\": true"), "{text}");
        assert_eq!(pad_from_text(&text).0, PadConfig::default());
        // the pad keys do not upset the main settings
        assert_eq!(from_file_text(&text).unwrap().0, Config::default());
    }

    #[test]
    fn pad_settings_from_file() {
        let d = tmp("pad");
        // missing file -> defaults
        assert_eq!(load_pad(&d), PadConfig::default());
        std::fs::write(config_path(&d), r#"{"pad_button": "Y", "pad_hold_ms": 300}"#).unwrap();
        let p = load_pad(&d);
        assert_eq!((p.button, p.hold_ms), (3, 300));
        // broken file -> defaults, file left as is
        let bad = r#"{ "pad_button": "Y", }"#;
        std::fs::write(config_path(&d), bad).unwrap();
        assert_eq!(load_pad(&d), PadConfig::default());
        assert_eq!(std::fs::read_to_string(config_path(&d)).unwrap(), bad);
        let _ = std::fs::remove_dir_all(&d);
    }

    // B45: a valid older config.json without the pad keys gets the pad defaults and is never rewritten
    #[test]
    fn old_config_without_pad_keys_is_left_alone() {
        let d = tmp("oldpad");
        let old = "{\n  \"hotkey\": \"Insert\",\n  \"popup_seconds\": 6\n}";
        std::fs::write(config_path(&d), old).unwrap();
        assert_eq!(Config::load(&d).hotkey_vk, 0x2D);
        assert_eq!(load_pad(&d), PadConfig::default());
        assert_eq!(std::fs::read_to_string(config_path(&d)).unwrap(), old);
        let _ = std::fs::remove_dir_all(&d);
    }

    // v2: sort and league share state.json; saving one keeps the other
    #[test]
    fn state_keys_kept_apart() {
        use crate::v2types::Sort;
        let d = tmp("v2state");
        assert_eq!(load_sort(&d), Sort::Cheapest, "missing file");
        save_sort(&d, Sort::Newest).unwrap();
        save_last_league(&d, "Covens").unwrap();
        assert_eq!((load_sort(&d), load_last_league(&d).as_deref()), (Sort::Newest, Some("Covens")));
        save_sort(&d, Sort::Cheapest).unwrap();
        assert_eq!(load_last_league(&d).as_deref(), Some("Covens"));
        assert_eq!(load_league_pick(&d), None);
        save_league_pick(&d, "Hardcore Covens").unwrap();
        assert_eq!(load_league_pick(&d).as_deref(), Some("Hardcore Covens"));
        assert_eq!((load_sort(&d), load_last_league(&d).as_deref()), (Sort::Cheapest, Some("Covens")), "pick keeps the other keys");
        std::fs::write(state_path(&d), "{ broken").unwrap();
        assert_eq!(load_sort(&d), Sort::Cheapest);
        assert_eq!(load_league_pick(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    // B37: a blank league is no override
    #[test]
    fn blank_league_is_none() {
        assert_eq!(from_file_text(r#"{"league": ""}"#).unwrap().0.league, None);
        assert_eq!(from_file_text(r#"{"league": "   "}"#).unwrap().0.league, None);
        assert_eq!(from_file_text(r#"{"league": " Covens "}"#).unwrap().0.league.as_deref(), Some("Covens"));
    }
    /// integration-4: state.json saves from two threads at once never lose a key.
    #[test]
    fn v2r1_state_saves_from_two_threads_keep_every_key() {
        let dir = std::env::temp_dir().join(format!("poepc-state-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for n in 0..40 {
                        update_state(&dir, &format!("k{i}"), json!(n)).unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(state_path(&dir)).unwrap()).unwrap();
        for i in 0..4 {
            assert_eq!(v[format!("k{i}")], json!(39), "key k{i} lost: {v}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
