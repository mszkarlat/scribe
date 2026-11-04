// Rendered diagrams, keyed by content hash: in memory for this run, on disk across runs.
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::atomic::{ensure_dir, write_file_atomic};

use super::kitty::{MAX_CELLS, MAX_PNG_BYTES};
use super::render::{RenderRequest, Rendered};

/// Images kept in memory per run; older ones are read back from disk if asked for again.
const MEMORY_ENTRIES: usize = 64;
/// The disk cache is pruned to this many images and bytes, least recently used first.
const DISK_ENTRIES: usize = 256;
const DISK_BYTES: u64 = 200 * 1024 * 1024;
const PNG_SIGNATURE: [u8; 4] = [0x89, b'P', b'N', b'G'];

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache")
        });
    base.join("scribe")
}

/// The running binary's size and modification time. Part of every key, so a rebuild or an
/// upgrade starts a fresh cache: an image drawn by another build (another renderer, theme or
/// font) is never shown.
fn build_identity() -> io::Result<String> {
    let meta = fs::metadata(std::env::current_exe()?)?;
    let modified = meta
        .modified()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    Ok(format!("{}-{}", meta.len(), modified.as_nanos()))
}

pub struct DiagramCache {
    dir: PathBuf,
    disk: bool,
    build: String,
    memory: HashMap<String, Rendered>,
    order: VecDeque<String>,
}

fn valid_cells(n: usize) -> bool {
    (1..=MAX_CELLS).contains(&n)
}

impl DiagramCache {
    /// `disk` off (`--no-cache`): memory only.
    pub fn new(dir: PathBuf, disk: bool) -> DiagramCache {
        // A cache folder others can write to (shared, or a symlink planted for it) is not used:
        // its images go to the terminal as they are. Nor is one this build cannot tell its own
        // images apart in: without the binary's identity, keys from other builds would match.
        let identity = build_identity();
        let disk = disk && private_dir(&dir) && identity.is_ok();
        DiagramCache {
            dir,
            disk,
            build: identity.unwrap_or_default(),
            memory: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The key of a render: this build and everything the request holds.
    pub fn key(&self, request: &RenderRequest) -> String {
        let json = serde_json::to_vec(&(&self.build, request)).unwrap_or_default();
        let digest = Sha256::digest(&json);
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A cached render. A damaged or tampered file reads as a miss, never as a layout that fails.
    pub fn get(&mut self, key: &str) -> Option<Rendered> {
        if let Some(hit) = self.memory.get(key) {
            return Some(hit.clone());
        }
        if !self.disk {
            return None;
        }
        let (meta, _) = read_capped(&self.dir.join(format!("{key}.json")), MAX_META_BYTES)?;
        let (png, png_file) = read_capped(&self.dir.join(format!("{key}.png")), MAX_PNG_BYTES)?;
        let mut r: Rendered = serde_json::from_slice(&meta).ok()?;
        if !valid_cells(r.cols)
            || !valid_cells(r.rows)
            || png.len() < 8
            || png.len() > MAX_PNG_BYTES
            || png[..4] != PNG_SIGNATURE
        {
            return None;
        }
        r.png = png;
        // Mark it used, for pruning, through the file already open (never reopened by name).
        // Best effort: a cache that cannot be touched is pruned by write time instead.
        let _ = png_file.set_modified(SystemTime::now());
        self.remember(key, r.clone());
        Some(r)
    }

    /// Keep a render. A disk failure is the caller's to report; the render stays in memory.
    pub fn set(&mut self, key: &str, r: &Rendered) -> io::Result<()> {
        self.remember(key, r.clone());
        if !self.disk {
            return Ok(());
        }
        ensure_dir(&self.dir)?;
        let meta = serde_json::to_vec(r).map_err(io::Error::other)?;
        write_file_atomic(&self.dir.join(format!("{key}.png")), &r.png)?;
        write_file_atomic(&self.dir.join(format!("{key}.json")), &meta)?;
        prune(&self.dir, DISK_ENTRIES, DISK_BYTES)
    }

    fn remember(&mut self, key: &str, r: Rendered) {
        if self.memory.insert(key.to_string(), r).is_none() {
            self.order.push_back(key.to_string());
        }
        while self.order.len() > MEMORY_ENTRIES {
            if let Some(old) = self.order.pop_front() {
                self.memory.remove(&old);
            }
        }
    }
}

/// The largest metadata file read: a few numbers.
const MAX_META_BYTES: usize = 4096;

/// The cache folder is this user's alone: a real folder (not a symlink), owned by this user, not
/// writable by others. A folder not made yet is (it is made 0700).
fn private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            // SAFETY: geteuid has no preconditions.
            let me = unsafe { libc::geteuid() };
            meta.is_dir() && meta.uid() == me && meta.mode() & 0o022 == 0
        }
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// A cache file's bytes, if it is a regular file (never a symlink, FIFO or device) of at most
/// `max` bytes; the open file too.
fn read_capped(path: &Path, max: usize) -> Option<(Vec<u8>, fs::File)> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    (&file).take(max as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= max).then_some((bytes, file))
}

/// Keep the disk cache bounded: every width, theme and edit of a diagram adds an image. Leftovers
/// go too: a temporary file from a process killed mid-write, and a `.json` whose image is gone.
/// Another scribe may be pruning at once, so a file gone between the listing and its stat is skipped.
fn prune(dir: &Path, max_entries: usize, max_bytes: u64) -> io::Result<()> {
    let stale = SystemTime::now() - Duration::from_secs(60);
    let mut pngs: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut jsons: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        match path.extension().and_then(|e| e.to_str()) {
            Some("png") => pngs.push((modified, meta.len(), path)),
            Some("json") => jsons.push(path),
            Some("tmp") if modified < stale => remove_if_there(&path)?,
            _ => {}
        }
    }
    for json in jsons {
        if !json.with_extension("png").exists() {
            remove_if_there(&json)?;
        }
    }
    let mut count = pngs.len();
    let mut bytes: u64 = pngs.iter().map(|p| p.1).sum();
    pngs.sort();
    for (_, size, png) in pngs {
        if count <= max_entries && bytes <= max_bytes {
            break;
        }
        remove_if_there(&png)?;
        remove_if_there(&png.with_extension("json"))?;
        count -= 1;
        bytes -= size;
    }
    Ok(())
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_from_another_build_never_match() {
        let request = RenderRequest {
            source: "flowchart TD\n  A --> B".into(),
            bg: "#000000".into(),
            fg: "#ffffff".into(),
            max_cols: 80,
            cell_w: 10,
            cell_h: 20,
        };
        assert!(build_identity().is_ok());
        let mut cache = DiagramCache::new(std::env::temp_dir().join("scribe-key-test"), false);
        let this_build = cache.key(&request);
        assert_eq!(cache.key(&request), this_build);
        cache.build = "another build".into();
        assert_ne!(cache.key(&request), this_build);
    }

    fn rendered() -> Rendered {
        Rendered {
            png: vec![0x89, b'P', b'N', b'G', 0, 0, 0, 0, 1],
            cols: 4,
            rows: 2,
            width: 80,
            height: 84,
        }
    }

    #[test]
    fn a_render_survives_on_disk_and_damage_reads_as_a_miss() {
        let dir = std::env::temp_dir().join(format!("scribe-cache-{}", std::process::id()));
        let mut cache = DiagramCache::new(dir.clone(), true);
        cache.set("k", &rendered()).unwrap();
        let mut fresh = DiagramCache::new(dir.clone(), true);
        assert_eq!(fresh.get("k").map(|r| (r.cols, r.png.len())), Some((4, 9)));
        fs::write(dir.join("k.png"), b"not a png").unwrap();
        let mut damaged = DiagramCache::new(dir.clone(), true);
        assert!(damaged.get("k").is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pruning_keeps_the_newest() {
        let dir = std::env::temp_dir().join(format!("scribe-prune-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            fs::write(dir.join(format!("{i}.png")), [0u8; 10]).unwrap();
            fs::write(dir.join(format!("{i}.json")), b"{}").unwrap();
            let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1000 + i);
            fs::File::options()
                .write(true)
                .open(dir.join(format!("{i}.png")))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        prune(&dir, 2, u64::MAX).unwrap();
        let mut left: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["3.json", "3.png", "4.json", "4.png"]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
