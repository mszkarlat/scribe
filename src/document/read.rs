// Reading a file that may not be a regular one. Browse mode can put anything on screen (a FIFO,
// a device, a symlink to either), and reading a FIFO with no writer blocks forever, while opening
// a device can have effects of its own (a serial port resets the board on it).
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Regular {
    /// Read as text (invalid UTF-8 replaced).
    Text { source: String, size: u64 },
    /// A folder: not read.
    Dir { size: u64 },
    /// Anything that is not a regular file (a device, socket or pipe): never opened.
    Special { size: u64 },
    /// A regular file over the size limit: not read.
    Large { size: u64 },
}

/// Not to be read, and why; None for a regular file within the limit.
fn kind_of(meta: &Metadata, max_bytes: u64) -> Option<Regular> {
    let size = meta.len();
    if meta.is_dir() {
        return Some(Regular::Dir { size });
    }
    if !meta.is_file() {
        return Some(Regular::Special { size });
    }
    if size > max_bytes {
        return Some(Regular::Large { size });
    }
    None
}

/// Read `path` as text only if it is a regular file of at most `max_bytes`. It is checked by name
/// first (following symlinks), so nothing else is ever opened, then opened without blocking and
/// checked again through the handle, so a FIFO swapped in between cannot hang the reader.
/// Filesystem errors (not found, permission denied) are returned as they are.
pub fn read_regular(path: &Path, max_bytes: u64) -> io::Result<Regular> {
    if let Some(skip) = kind_of(&std::fs::metadata(path)?, max_bytes) {
        return Ok(skip);
    }
    let mut file: File = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if let Some(swapped) = kind_of(&meta, max_bytes) {
        return Ok(swapped);
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    // A file still growing (a live log) is read no further than the limit allows.
    (&mut file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Ok(Regular::Large {
            size: bytes.len() as u64,
        });
    }
    let source = String::from_utf8_lossy(&bytes).into_owned();
    Ok(Regular::Text {
        source,
        size: meta.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("scribe-read-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_regular_files_and_names_the_rest() {
        let dir = temp_dir("kinds");
        let file = dir.join("a.md");
        std::fs::write(&file, "hello").unwrap();
        assert_eq!(
            read_regular(&file, 100).unwrap(),
            Regular::Text {
                source: "hello".into(),
                size: 5
            }
        );
        assert_eq!(read_regular(&file, 4).unwrap(), Regular::Large { size: 5 });
        assert!(matches!(
            read_regular(&dir, 100).unwrap(),
            Regular::Dir { .. }
        ));
        assert_eq!(
            read_regular(&dir.join("gone"), 100).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn never_opens_a_pipe() {
        let dir = temp_dir("fifo");
        let fifo = dir.join("pipe");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(matches!(
            read_regular(&fifo, 100).unwrap(),
            Regular::Special { .. }
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
