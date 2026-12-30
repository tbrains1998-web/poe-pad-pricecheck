//! Currency / item icons (owner: icons, MEDIUM). recon/v2-ui.md section 1. Tests: tests/v2_icons.rs.
//!
//! - Trade static data (GET STATIC_URL) gives id -> text + relative image path. Fetched once per run in the
//!   background, saved to `<data dir>/trade-static.json`; the saved copy is used until then / when offline.
//! - Full URL = CDN + path (never poe.ninja + path: 404).
//! - Disk cache `<data dir>/icons/<id>.png`, kept forever (paths are versioned). chaos + divine are baked in.
//! - `Icons::get` NEVER blocks and never downloads on the draw path: unknown icon -> queue one background
//!   download (one try per icon, a failed one is not tried again for 10 min, no retry loop) and return None;
//!   the caller draws `fallback_text`. When a download finishes, `notify` runs (app.rs posts a redraw message).

use crate::types::{AppError, Result};
use crate::v2types::IconId;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const STATIC_URL: &str = "https://www.pathofexile.com/api/trade/data/static";
pub const CDN: &str = "https://web.poecdn.com";
pub const STATIC_CACHE_FILE: &str = "trade-static.json";

const CHAOS_PNG: &[u8] = include_bytes!("../assets/chaos.png");
const DIVINE_PNG: &[u8] = include_bytes!("../assets/divine.png");

/// A failed icon (or a failed static-data fetch) is not tried again before this.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// Icons are 48x48; anything far bigger is not an icon (and must not eat memory).
const MAX_SIDE: u32 = 1024;

/// Decoded icon: premultiplied BGRA8, row-major, no padding (what a D2D bitmap wants).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub bgra_premul: Vec<u8>,
}

/// One trade static entry.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StaticEntry {
    pub id: String,
    pub text: String,
    /// Relative path ("/gen/image/..."), None for entries without an image (cards, beasts, ...).
    pub image: Option<String>,
}

/// Trade static data (samples/api/trade-data-static.json). "sep" entries skipped.
#[derive(Debug, Clone, Default)]
pub struct StaticData {
    by_id: HashMap<String, StaticEntry>,
    /// lowercase text -> id (first one wins)
    by_name: HashMap<String, String>,
}

impl StaticData {
    pub fn from_json(json: &str) -> Result<StaticData> {
        let v: serde_json::Value = serde_json::from_str(json)?;
        let groups = v["result"].as_array().ok_or_else(|| AppError::Parse("trade static data: no result list".into()))?;
        let mut out = StaticData::default();
        for e in groups.iter().filter_map(|g| g["entries"].as_array()).flatten() {
            let Some(id) = e["id"].as_str().filter(|id| !id.is_empty() && *id != "sep") else { continue };
            let text = e["text"].as_str().unwrap_or("").to_string();
            let image = e["image"].as_str().filter(|p| !p.is_empty()).map(str::to_string);
            let key = text.trim().to_lowercase();
            if !key.is_empty() {
                out.by_name.entry(key).or_insert_with(|| id.to_string());
            }
            out.by_id.entry(id.to_string()).or_insert(StaticEntry { id: id.to_string(), text, image });
        }
        Ok(out)
    }
    pub fn entry(&self, id: &str) -> Option<&StaticEntry> {
        self.by_id.get(id)
    }
    /// CDN + image path. None = unknown id or no image.
    pub fn image_url(&self, id: &str) -> Option<String> {
        let path = self.entry(id)?.image.as_deref()?;
        if path.starts_with("https://") {
            return Some(path.to_string());
        }
        // never poe.ninja + path (404): relative paths always go to the CDN
        Some(if path.starts_with('/') { format!("{CDN}{path}") } else { format!("{CDN}/{path}") })
    }
    /// Entry text -> id, case-insensitive ("DIVINE ORB" -> "divine"). None = unknown.
    pub fn id_for_name(&self, name: &str) -> Option<String> {
        self.by_name.get(&name.trim().to_lowercase()).cloned()
    }
}

/// Short text drawn instead of a missing icon: chaos "c", divine "div", exalted "ex", mirror "mirror", else the id.
pub fn fallback_text(id: &str) -> String {
    match id {
        "chaos" => "c",
        "divine" => "div",
        "exalted" => "ex",
        other => other,
    }
    .to_string()
}

/// Baked-in PNG bytes for "chaos" / "divine". Finished code.
pub fn baked(id: &str) -> Option<&'static [u8]> {
    match id {
        "chaos" => Some(CHAOS_PNG),
        "divine" => Some(DIVINE_PNG),
        _ => None,
    }
}

/// PNG bytes -> premultiplied BGRA (`image` crate). None = not a PNG / broken.
pub fn decode_png(bytes: &[u8]) -> Option<IconImage> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut bgra_premul = rgba.into_raw();
    for p in bgra_premul.chunks_exact_mut(4) {
        let a = p[3] as u32;
        let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        let (r, g, b) = (pm(p[0]), pm(p[1]), pm(p[2]));
        p[0] = b;
        p[1] = g;
        p[2] = r;
    }
    Some(IconImage { width, height, bgra_premul })
}

/// `<dir>/icons/<id>.png`; the id is cleaned to [a-z0-9_-] so it can never leave the folder.
pub fn cache_file(data_dir: &Path, id: &str) -> PathBuf {
    let mut name: String = id
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if name.is_empty() {
        name.push('_');
    }
    data_dir.join("icons").join(format!("{name}.png"))
}

type FetchText = Arc<dyn Fn(&str) -> Result<String> + Send + Sync>;
type FetchBytes = Arc<dyn Fn(&str) -> Result<Vec<u8>> + Send + Sync>;
type Done = Arc<Mutex<Vec<(IconId, Option<IconImage>)>>>;

/// Icon store for the UI thread.
pub struct Icons {
    data_dir: PathBuf,
    /// Ready icons (only Some is stored; failures live in `failed`).
    mem: HashMap<IconId, Option<Arc<IconImage>>>,
    notify: Arc<dyn Fn() + Send + Sync>,
    /// Queued / downloading right now.
    pending: HashSet<IconId>,
    /// Last failure per id (no retry before RETRY_AFTER).
    failed: HashMap<IconId, Instant>,
    /// Background results, drained on the UI thread in `get`.
    done: Done,
    /// Worker queue; the thread starts on the first icon that is not local.
    tx: Option<Sender<IconId>>,
    fetch_text: FetchText,
    fetch_bytes: FetchBytes,
}

impl Icons {
    /// No network here; the static data load + downloads start lazily in the background.
    pub fn new(data_dir: &Path, notify: impl Fn() + Send + Sync + 'static) -> Icons {
        Icons::with_fetchers(data_dir, notify, Arc::new(crate::http::get), Arc::new(crate::http::get_bytes))
    }

    fn with_fetchers(data_dir: &Path, notify: impl Fn() + Send + Sync + 'static, fetch_text: FetchText, fetch_bytes: FetchBytes) -> Icons {
        Icons {
            data_dir: data_dir.to_path_buf(),
            mem: HashMap::new(),
            notify: Arc::new(notify),
            pending: HashSet::new(),
            failed: HashMap::new(),
            done: Arc::new(Mutex::new(Vec::new())),
            tx: None,
            fetch_text,
            fetch_bytes,
        }
    }

    /// Icon if ready (memory, disk cache, baked). Else queue a background download and return None.
    pub fn get(&mut self, id: &IconId) -> Option<Arc<IconImage>> {
        self.drain();
        if let Some(Some(img)) = self.mem.get(id) {
            return Some(img.clone());
        }
        if id.as_str().is_empty() || self.pending.contains(id) {
            return None;
        }
        if self.failed.get(id).is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return None;
        }
        // baked first, then the disk cache (a few KB, read once; a broken file is downloaded again)
        let local = baked(id.as_str())
            .and_then(decode_png)
            .or_else(|| std::fs::read(cache_file(&self.data_dir, id.as_str())).ok().and_then(|b| decode_png(&b)));
        if let Some(img) = local {
            let img = Arc::new(img);
            self.mem.insert(id.clone(), Some(img.clone()));
            return Some(img);
        }
        self.queue(id);
        None
    }

    /// Move finished background downloads into memory.
    fn drain(&mut self) {
        let done = match self.done.lock() {
            Ok(mut d) => std::mem::take(&mut *d),
            Err(p) => std::mem::take(&mut *p.into_inner()),
        };
        for (id, img) in done {
            self.pending.remove(&id);
            match img {
                Some(img) => {
                    self.failed.remove(&id);
                    self.mem.insert(id, Some(Arc::new(img)));
                }
                None => {
                    self.failed.insert(id, Instant::now());
                }
            }
        }
    }

    fn queue(&mut self, id: &IconId) {
        if self.tx.is_none() {
            let (tx, rx) = mpsc::channel();
            let w = Worker {
                data_dir: self.data_dir.clone(),
                done: self.done.clone(),
                notify: self.notify.clone(),
                fetch_text: self.fetch_text.clone(),
                fetch_bytes: self.fetch_bytes.clone(),
                statics: None,
                fresh: false,
                static_failed: None,
            };
            if let Err(e) = std::thread::Builder::new().name("icons".into()).spawn(move || w.run(rx)) {
                crate::log::write(format!("icons: could not start download thread: {e}"));
                self.failed.insert(id.clone(), Instant::now());
                return;
            }
            self.tx = Some(tx);
        }
        if self.tx.as_ref().is_some_and(|tx| tx.send(id.clone()).is_ok()) {
            self.pending.insert(id.clone());
        } else {
            // worker gone (panicked): a new one starts on the next miss; this id and the ones it still had
            // (never answered, crash-7) wait RETRY_AFTER instead of staying pending forever
            self.tx = None;
            let now = Instant::now();
            for p in self.pending.drain().chain([id.clone()]) {
                self.failed.insert(p, now);
            }
        }
    }
}

/// Background downloader: one icon at a time, one try each.
struct Worker {
    data_dir: PathBuf,
    done: Done,
    notify: Arc<dyn Fn() + Send + Sync>,
    fetch_text: FetchText,
    fetch_bytes: FetchBytes,
    statics: Option<StaticData>,
    /// Fetched from the network this run (else: saved copy or nothing).
    fresh: bool,
    static_failed: Option<Instant>,
}

impl Worker {
    fn run(mut self, rx: Receiver<IconId>) {
        for id in rx {
            // crash-7: a panic in a fetcher / the decoder fails this id only; the thread lives on, so `pending`
            // is always cleared by the result below
            let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.fetch(&id))).unwrap_or_else(|_| {
                crate::log::write(format!("icons: download of {} crashed", id.as_str()));
                None
            });
            match self.done.lock() {
                Ok(mut d) => d.push((id, img)),
                Err(p) => p.into_inner().push((id, img)),
            }
            (self.notify)();
        }
    }

    /// Static data: network once per run (failed -> again after RETRY_AFTER), saved copy until then.
    fn ensure_statics(&mut self) {
        if self.fresh || self.static_failed.is_some_and(|t| t.elapsed() < RETRY_AFTER) {
            return;
        }
        let cache = self.data_dir.join(STATIC_CACHE_FILE);
        match (self.fetch_text)(STATIC_URL).and_then(|t| StaticData::from_json(&t).map(|s| (t, s))) {
            Ok((text, s)) => {
                if let Err(e) = std::fs::create_dir_all(&self.data_dir).and_then(|_| std::fs::write(&cache, text)) {
                    crate::log::write(format!("icons: could not save trade static data: {e}"));
                }
                self.statics = Some(s);
                self.fresh = true;
                return;
            }
            Err(e) => {
                self.static_failed = Some(Instant::now());
                crate::log::write(format!("icons: trade static data download failed ({e}), using saved copy"));
            }
        }
        if self.statics.is_none() {
            match std::fs::read_to_string(&cache).map_err(Into::into).and_then(|t| StaticData::from_json(&t)) {
                Ok(s) => self.statics = Some(s),
                Err(e) => crate::log::write(format!("icons: no saved trade static data: {e}")),
            }
        }
    }

    fn fetch(&mut self, id: &IconId) -> Option<IconImage> {
        self.ensure_statics();
        // unknown id / no image: text fallback (not logged, it is normal for cards etc.)
        let url = self.statics.as_ref().and_then(|s| s.image_url(id.as_str()))?;
        let bytes = match (self.fetch_bytes)(&url) {
            Ok(b) => b,
            Err(e) => {
                crate::log::write(format!("icons: download of {} failed: {e}", id.as_str()));
                return None;
            }
        };
        let Some(img) = decode_png(&bytes) else {
            crate::log::write(format!("icons: {} is not a usable PNG", id.as_str()));
            return None;
        };
        let file = cache_file(&self.data_dir, id.as_str());
        let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&file, &bytes));
        if let Err(e) = saved {
            crate::log::write(format!("icons: could not save {}: {e}", file.display()));
        }
        Some(img)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const STATIC: &str = r#"{"result":[{"id":"Currency","entries":[
        {"id":"alch","text":"Orb of Alchemy","image":"/gen/image/x/alch.png"},
        {"id":"sep","text":""},
        {"id":"broken","text":"Broken","image":"/gen/image/x/broken.png"},
        {"id":"card","text":"A Card"}]}]}"#;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poepc-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn background_download_caches_and_does_not_retry() {
        let dir = temp_dir("bg");
        let static_calls = Arc::new(AtomicUsize::new(0));
        let byte_calls = Arc::new(AtomicUsize::new(0));
        let (sc, bc) = (static_calls.clone(), byte_calls.clone());
        let (ntx, nrx) = mpsc::channel::<()>();
        let mut icons = Icons::with_fetchers(
            &dir,
            move || {
                let _ = ntx.send(());
            },
            Arc::new(move |url: &str| {
                sc.fetch_add(1, Ordering::SeqCst);
                assert_eq!(url, STATIC_URL);
                Ok(STATIC.to_string())
            }),
            Arc::new(move |url: &str| {
                bc.fetch_add(1, Ordering::SeqCst);
                if url.ends_with("alch.png") {
                    assert_eq!(url, "https://web.poecdn.com/gen/image/x/alch.png");
                    Ok(CHAOS_PNG.to_vec())
                } else {
                    Ok(b"junk".to_vec())
                }
            }),
        );
        let wait = || nrx.recv_timeout(Duration::from_secs(10)).expect("notify");

        // baked: no network at all
        assert!(icons.get(&IconId::new("chaos")).is_some());
        assert_eq!(static_calls.load(Ordering::SeqCst), 0);

        let alch = IconId::new("alch");
        assert!(icons.get(&alch).is_none(), "first ask never blocks");
        let _ = icons.get(&alch); // may already be done; must not queue a second download (byte_calls below)
        wait();
        let img = icons.get(&alch).expect("ready after notify");
        assert_eq!((img.width, img.height), (48, 48));
        assert!(cache_file(&dir, "alch").exists(), "saved to disk");
        assert!(dir.join(STATIC_CACHE_FILE).exists(), "static data saved");

        // broken PNG + unknown id + no-image id: fail once, not retried
        for id in ["broken", "nope", "card"] {
            assert!(icons.get(&IconId::new(id)).is_none());
            wait();
            assert!(icons.get(&IconId::new(id)).is_none());
            assert!(icons.get(&IconId::new(id)).is_none());
        }
        assert_eq!(static_calls.load(Ordering::SeqCst), 1, "static data fetched once per run");
        assert_eq!(byte_calls.load(Ordering::SeqCst), 2, "alch + broken, each once");
        assert!(nrx.recv_timeout(Duration::from_millis(200)).is_err(), "no extra downloads");

        // a new store reads the disk cache without network
        let mut again = Icons::with_fetchers(&dir, || {}, Arc::new(|_: &str| panic!("no network")), Arc::new(|_: &str| panic!("no network")));
        assert!(again.get(&alch).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_uses_saved_static_copy() {
        let dir = temp_dir("offline");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(STATIC_CACHE_FILE), STATIC).unwrap();
        let (ntx, nrx) = mpsc::channel::<()>();
        let mut icons = Icons::with_fetchers(
            &dir,
            move || {
                let _ = ntx.send(());
            },
            Arc::new(|_: &str| Err(AppError::Network("offline".into()))),
            Arc::new(|_: &str| Ok(DIVINE_PNG.to_vec())),
        );
        assert!(icons.get(&IconId::new("alch")).is_none());
        nrx.recv_timeout(Duration::from_secs(10)).expect("notify");
        assert!(icons.get(&IconId::new("alch")).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// crash-7: a fetcher panic fails that one id (not pending forever) and the download thread keeps working.
    #[test]
    fn v2r1_fetch_panic_does_not_stick_pending() {
        let dir = temp_dir("panic");
        let (ntx, nrx) = mpsc::channel::<()>();
        let mut icons = Icons::with_fetchers(
            &dir,
            move || {
                let _ = ntx.send(());
            },
            Arc::new(|_: &str| Ok(STATIC.to_string())),
            Arc::new(|url: &str| if url.ends_with("alch.png") { panic!("decoder blew up") } else { Ok(CHAOS_PNG.to_vec()) }),
        );
        let alch = IconId::new("alch");
        assert!(icons.get(&alch).is_none());
        nrx.recv_timeout(Duration::from_secs(10)).expect("a crashed download still answers");
        assert!(icons.get(&alch).is_none(), "failed: text fallback until RETRY_AFTER");
        assert!(!icons.pending.contains(&alch) && icons.failed.contains_key(&alch), "not stuck in pending");
        // the same thread still serves the next id
        let broken = IconId::new("broken");
        assert!(icons.get(&broken).is_none());
        nrx.recv_timeout(Duration::from_secs(10)).expect("thread still alive");
        assert!(icons.get(&broken).is_some());

        // a dead thread: ids it still had move to `failed` on the next send
        icons.pending.insert(IconId::new("lost"));
        let (dead_tx, dead_rx) = mpsc::channel::<IconId>();
        drop(dead_rx);
        icons.tx = Some(dead_tx);
        icons.queue(&IconId::new("new"));
        assert!(icons.pending.is_empty() && icons.failed.contains_key(&IconId::new("lost")) && icons.failed.contains_key(&IconId::new("new")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn premultiply_maths() {
        let mut img = image::RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([200, 100, 50, 128]));
        img.put_pixel(1, 0, image::Rgba([255, 255, 255, 0]));
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let out = decode_png(&png).unwrap();
        assert_eq!(out.bgra_premul, vec![25, 50, 100, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn urls_and_names() {
        let s = StaticData::from_json(STATIC).unwrap();
        assert_eq!(s.image_url("alch").as_deref(), Some("https://web.poecdn.com/gen/image/x/alch.png"));
        assert_eq!(s.image_url("card"), None);
        assert_eq!(s.id_for_name("a card").as_deref(), Some("card"));
        assert!(StaticData::from_json("{}").is_err());
        assert!(StaticData::from_json("not json").is_err());
        assert_eq!(cache_file(Path::new("d"), ""), Path::new("d").join("icons").join("_.png"));
    }
}
