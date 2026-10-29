// Remembered reading positions per file, under $XDG_STATE_HOME/scribe/: the exact source line at
// the top (see nav/anchor.rs) and, inside a block, the row offset and the block's height then.
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::atomic::{ensure_dir, write_file_atomic};

const MAX_ENTRIES: usize = 500;

/// A remembered position: source line, plus the row inside its block (of `rows`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedPosition {
    pub line: usize,
    pub row: usize,
    pub rows: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Entry {
    line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    row: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rows: Option<usize>,
    /// When it was saved, ms since the epoch: the oldest entries are pruned first.
    #[serde(default)]
    at: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StateFile {
    version: u32,
    files: BTreeMap<String, Entry>,
}

pub fn state_dir() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    base.join("scribe")
}

/// The state file, or an empty one when there is none yet. A file that cannot be read or parsed
/// is an error: the caller says so rather than overwrite what someone may want to keep.
fn read(dir: &Path) -> io::Result<StateFile> {
    let path = dir.join("positions.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(StateFile {
                version: 1,
                files: BTreeMap::new(),
            });
        }
        Err(e) => return Err(e),
    };
    serde_json::from_str(&text).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", path.display()),
        )
    })
}

fn key_of(file: &Path) -> io::Result<String> {
    Ok(std::path::absolute(file)?.to_string_lossy().into_owned())
}

/// The remembered position for `file`, if any.
pub fn load_saved_position(file: &Path, dir: &Path) -> io::Result<Option<SavedPosition>> {
    let state = read(dir)?;
    let Some(entry) = state.files.get(&key_of(file)?) else {
        return Ok(None);
    };
    if entry.line < 1 {
        return Ok(None);
    }
    let rows = entry.rows.filter(|&r| r >= 1).unwrap_or(1);
    let row = entry.row.filter(|&r| r < rows).unwrap_or(0);
    Ok(Some(SavedPosition {
        line: entry.line,
        row,
        rows: if row > 0 { rows } else { 1 },
    }))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Remember a position for `file`. None (the very top) forgets it, as does line 1 with no row.
/// Written atomically.
pub fn save_position(file: &Path, pos: Option<SavedPosition>, dir: &Path) -> io::Result<()> {
    let mut state = read(dir)?;
    state.version = 1;
    let key = key_of(file)?;
    match pos {
        Some(p) if p.line > 1 || p.row > 0 => {
            let (row, rows) = if p.row > 0 {
                (Some(p.row), Some(p.rows))
            } else {
                (None, None)
            };
            state.files.insert(
                key,
                Entry {
                    line: p.line,
                    row,
                    rows,
                    at: now_ms(),
                },
            );
        }
        _ => {
            state.files.remove(&key);
        }
    }
    if state.files.len() > MAX_ENTRIES {
        let mut by_age: Vec<(u64, String)> =
            state.files.iter().map(|(k, e)| (e.at, k.clone())).collect();
        by_age.sort();
        let excess = state.files.len() - MAX_ENTRIES;
        for (_, k) in by_age.into_iter().take(excess) {
            state.files.remove(&k);
        }
    }
    ensure_dir(dir)?;
    let json = serde_json::to_vec(&state).map_err(io::Error::other)?;
    write_file_atomic(&dir.join("positions.json"), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_loads_and_forgets() {
        let dir =
            std::env::temp_dir().join(format!("scribe-state-{}-{}", std::process::id(), now_ms()));
        let file = Path::new("/tmp/some-doc.md");
        assert_eq!(load_saved_position(file, &dir).unwrap(), None);
        let pos = SavedPosition {
            line: 12,
            row: 2,
            rows: 5,
        };
        save_position(file, Some(pos), &dir).unwrap();
        assert_eq!(load_saved_position(file, &dir).unwrap(), Some(pos));
        save_position(file, None, &dir).unwrap();
        assert_eq!(load_saved_position(file, &dir).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_corrupt_file_is_an_error_not_an_empty_state() {
        let dir = std::env::temp_dir().join(format!(
            "scribe-state-bad-{}-{}",
            std::process::id(),
            now_ms()
        ));
        ensure_dir(&dir).unwrap();
        std::fs::write(dir.join("positions.json"), "[1, 2").unwrap();
        assert!(load_saved_position(Path::new("/x.md"), &dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
