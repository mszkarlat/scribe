// Loading a file picked in the explorer. Any file can be picked, so what cannot be shown as text
// (a binary, a huge file, a pipe, an unreadable file) becomes a one-line notice in the viewer
// instead of an error: browsing never stops on a file.
use std::io;
use std::path::Path;

use crate::document::read::{Regular, read_regular};
use crate::document::{Block, Doc, Inline, Lines, parse_file};

/// Files larger than this are not previewed until asked for (`r`): every preview lays the whole
/// file out.
pub const PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// The find box's preview reads files up to this size; past it, a notice with the size.
pub const PREVIEW_BOX_MAX: u64 = 256 * 1024;
/// A NUL in the first this-many characters marks a binary file, as git and grep decide.
const SNIFF: usize = 8000;

#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub doc: Doc,
    /// The text shown, diffed against on changes; "" for a notice.
    pub source: String,
    /// False for a notice: nothing to watch, edit-reload or remember a position in.
    pub text: bool,
}

/// A notice in the viewer: one italic line, built as a tree so nothing in it is read as markdown.
pub fn notice(message: &str) -> Loaded {
    let para = Block::Paragraph {
        inlines: vec![Inline::Emphasis(vec![Inline::Text(message.to_string())])],
        lines: Lines { start: 1, end: 1 },
    };
    Loaded {
        doc: Doc { blocks: vec![para] },
        source: String::new(),
        text: false,
    }
}

/// 1.5 KB, 3.2 MB: a size for a notice. Never four digits: 1000 MB is "1.0 GB".
pub fn format_size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut n = bytes as f64 / 1024.0;
    let mut u = 0;
    while n.round() >= 1000.0 && u < units.len() - 1 {
        n /= 1024.0;
        u += 1;
    }
    if n < 10.0 {
        format!("{n:.1} {}", units[u])
    } else {
        format!("{} {}", n.round(), units[u])
    }
}

pub fn looks_binary(source: &str) -> bool {
    source.chars().take(SNIFF).any(|c| c == '\0')
}

/// Contents read from disk, as shown: a binary becomes a notice.
pub fn from_source(
    path: &Path,
    source: String,
    bytes: u64,
    known_extension: impl Fn(&str) -> bool,
) -> Loaded {
    if looks_binary(&source) {
        return notice(&format!("binary file ({}), not shown", format_size(bytes)));
    }
    let doc = parse_file(path, &source, known_extension);
    Loaded {
        doc,
        source,
        text: true,
    }
}

/// Load `path` for the viewer; never fails. Only a regular file is opened and read (a device or
/// FIFO is never opened); past `max_bytes` the file is not read at all.
pub fn load_file(path: &Path, max_bytes: u64, known_extension: impl Fn(&str) -> bool) -> Loaded {
    let large = |size| {
        format!(
            "large file ({}), not shown: press r to show it",
            format_size(size)
        )
    };
    load(path, max_bytes, large, known_extension)
}

/// Load `path` for the find box's preview, as `load_file` does, up to `PREVIEW_BOX_MAX`.
pub fn preview_file(path: &Path, known_extension: impl Fn(&str) -> bool) -> Loaded {
    let large = |size| format!("large file ({}), not previewed", format_size(size));
    load(path, PREVIEW_BOX_MAX, large, known_extension)
}

/// A file read up to `max_bytes`, or the notice saying why not; `large` words the notice for a
/// file past the limit.
fn load(
    path: &Path,
    max_bytes: u64,
    large: impl Fn(u64) -> String,
    known_extension: impl Fn(&str) -> bool,
) -> Loaded {
    let read = match read_regular(path, max_bytes) {
        Ok(read) => read,
        Err(e) => return read_failure(path, &e),
    };
    match read {
        Regular::Dir { .. } => notice("a folder: open it in the explorer"),
        Regular::Special { .. } => {
            notice("not a regular file (a device, socket or pipe), not shown")
        }
        Regular::Large { size } => notice(&large(size)),
        Regular::Text { source, size } => from_source(path, source, size, known_extension),
    }
}

/// The notice for a file that could not be read.
fn read_failure(path: &Path, e: &io::Error) -> Loaded {
    match e.kind() {
        io::ErrorKind::NotFound => {
            let link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            notice(if link {
                "a broken symbolic link: its target does not exist"
            } else {
                "this file no longer exists"
            })
        }
        io::ErrorKind::PermissionDenied => notice("cannot read this file: permission denied"),
        _ => notice(&format!("cannot read this file: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note_text(l: &Loaded) -> String {
        format!("{:?}", l.doc)
    }

    #[test]
    fn sizes_read_as_people_do() {
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1024 * 1024 - 1), "1.0 MB");
        assert_eq!(format_size(999), "999 bytes");
        assert_eq!(format_size(1000 * 1024 * 1024), "1.0 GB");
        const { assert!(PREVIEW_MAX_BYTES > 1024 * 1024) };
    }

    #[test]
    fn text_and_notices() {
        let dir = std::env::temp_dir().join(format!("scribe-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let none = |_: &str| false;
        std::fs::write(dir.join("README.md"), "# Read me\n").unwrap();
        assert!(load_file(&dir.join("README.md"), PREVIEW_MAX_BYTES, none).text);
        std::fs::write(dir.join("b.bin"), [1u8, 0, 2]).unwrap();
        assert!(
            note_text(&load_file(&dir.join("b.bin"), PREVIEW_MAX_BYTES, none))
                .contains("binary file (3 bytes)")
        );
        assert!(note_text(&load_file(&dir.join("README.md"), 4, none)).contains("large file"));
        let big = dir.join("big.md");
        std::fs::write(&big, "x".repeat(PREVIEW_BOX_MAX as usize + 1)).unwrap();
        assert!(
            note_text(&preview_file(&big, none)).contains("large file (256 KB), not previewed")
        );
        assert!(preview_file(&dir.join("README.md"), none).text);
        assert!(note_text(&load_file(&dir, PREVIEW_MAX_BYTES, none)).contains("a folder"));
        assert!(
            note_text(&load_file(&dir.join("gone.md"), PREVIEW_MAX_BYTES, none))
                .contains("no longer exists")
        );
        std::os::unix::fs::symlink(dir.join("nowhere"), dir.join("dangling.md")).unwrap();
        assert!(
            note_text(&load_file(
                &dir.join("dangling.md"),
                PREVIEW_MAX_BYTES,
                none
            ))
            .contains("broken symbolic link")
        );
        std::process::Command::new("mkfifo")
            .arg(dir.join("pipe"))
            .status()
            .unwrap();
        assert!(
            note_text(&load_file(&dir.join("pipe"), PREVIEW_MAX_BYTES, none))
                .contains("not a regular file")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
