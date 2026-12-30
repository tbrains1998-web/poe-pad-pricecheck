//! Log file `<data dir>/poe-pad-pricecheck.log` (owner: shell builder).
//! Rotation: when the log passes 1 MB it is renamed to `poe-pad-pricecheck.old.log` (replacing the older one),
//! so both files together stay under about 2 MB.
//! Never log personal data (trade seller names, account names).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_BYTES: u64 = 1_000_000;

struct LogFile {
    path: PathBuf,
    file: File,
    size: u64,
}

static LOG: Mutex<Option<LogFile>> = Mutex::new(None);

pub fn log_path(dir: &Path) -> PathBuf {
    dir.join("poe-pad-pricecheck.log")
}

fn old_path(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

fn open(path: &Path) -> Option<LogFile> {
    let file = OpenOptions::new().create(true).append(true).open(path).ok()?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    Some(LogFile { path: path.to_path_buf(), file, size })
}

/// Move the full log aside and start a new one. On failure keep writing to the old file.
fn rotate(cur: &mut LogFile) {
    let old = old_path(&cur.path);
    let _ = std::fs::remove_file(&old);
    // on Windows a file opened by us can still be renamed (std opens with FILE_SHARE_DELETE)
    if std::fs::rename(&cur.path, &old).is_ok() {
        if let Some(f) = open(&cur.path) {
            *cur = f;
        }
    } else if let Ok(f) = OpenOptions::new().write(true).truncate(true).open(&cur.path) {
        // could not rename: start the file over instead of letting it grow
        *cur = LogFile { path: cur.path.clone(), file: f, size: 0 };
    }
}

/// Open (append) the log in `dir`, rotating first if it is already too big.
pub fn init(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let Some(mut f) = open(&log_path(dir)) else { return };
    if f.size > MAX_BYTES {
        rotate(&mut f);
    }
    if let Ok(mut g) = LOG.lock() {
        *g = Some(f);
    }
}

/// Append one line with local time. Silently does nothing before init.
pub fn write(msg: impl AsRef<str>) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, msg.as_ref()
    );
    // a panic while holding the lock must not silence the log for good
    let mut g = LOG.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(f) = g.as_mut() {
        if f.size + line.len() as u64 > MAX_BYTES {
            rotate(f);
        }
        if f.file.write_all(line.as_bytes()).is_ok() {
            f.size += line.len() as u64;
        }
        let _ = f.file.flush();
    }
}

/// Spam guard for diagnostic lines: at most `max` allowed per 1-second window.
pub struct Limit {
    start: Option<std::time::Instant>,
    n: u32,
    /// Lines refused in the window that ended last (reported once by the caller via `allow`).
    pub dropped: u32,
}

impl Limit {
    pub const fn new() -> Limit {
        Limit { start: None, n: 0, dropped: 0 }
    }

    /// true = log this line. A new window starts 1 s after the last one started.
    pub fn allow(&mut self, max: u32, now: std::time::Instant) -> bool {
        if self.start.is_none_or(|s| now.saturating_duration_since(s).as_millis() >= 1000) {
            self.start = Some(now);
            self.n = 0;
        }
        self.n += 1;
        if self.n > max {
            self.dropped += 1;
        }
        self.n <= max
    }
}

/// Write `msg` if `lim` allows (max per second); a line after dropped ones says how many were dropped.
pub fn write_limited(lim: &Mutex<Limit>, max: u32, msg: impl FnOnce() -> String) {
    let mut l = lim.lock().unwrap_or_else(|p| p.into_inner());
    if l.allow(max, std::time::Instant::now()) {
        let dropped = std::mem::take(&mut l.dropped);
        drop(l);
        let m = msg();
        write(if dropped > 0 { format!("{m} ({dropped} lines skipped before this)") } else { m });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_caps_lines_per_second() {
        let t0 = std::time::Instant::now();
        let mut l = Limit::new();
        let ok = (0..30).filter(|_| l.allow(20, t0)).count();
        assert_eq!(ok, 20);
        assert_eq!(l.dropped, 10);
        assert!(!l.allow(20, t0 + std::time::Duration::from_millis(999)));
        assert!(l.allow(20, t0 + std::time::Duration::from_millis(1000)), "new window");
    }

    #[test]
    fn rotates_and_stays_small() {
        let dir = std::env::temp_dir().join(format!("poepc-logtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = log_path(&dir);
        let mut f = open(&path).unwrap();
        let line = "x".repeat(999) + "\n";
        for _ in 0..2500 {
            // same steps as write(), on a private LogFile so the global log is not touched
            if f.size + line.len() as u64 > MAX_BYTES {
                rotate(&mut f);
            }
            f.file.write_all(line.as_bytes()).unwrap();
            f.size += line.len() as u64;
        }
        drop(f);
        let cur = std::fs::metadata(&path).unwrap().len();
        let old = std::fs::metadata(old_path(&path)).unwrap().len();
        assert!(cur <= MAX_BYTES && old <= MAX_BYTES, "cur {cur} old {old}");
        assert!(cur + old < 2_000_000);
        assert!(old > 900_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
