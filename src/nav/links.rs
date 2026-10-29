// Link hints: number the links on screen; resolve what a link points at; hand it to the desktop.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::layout::Line;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub label: String,
    pub url: Arc<str>,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

/// Label the links on lines [top, top + height). One URL gets one number wherever it appears.
/// Labels are zero-padded to a common length, so a number is complete as soon as it has that many
/// digits. `visible` filters out ranges clipped off screen (no-wrap mode).
pub fn assign_hints(
    lines: &[Line],
    top: usize,
    height: usize,
    visible: impl Fn(usize, usize) -> bool,
) -> Vec<Hint> {
    let mut order: Vec<Arc<str>> = Vec::new();
    let mut found: Vec<(Arc<str>, usize, usize, usize)> = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(top).take(height) {
        for r in &line.links {
            if !visible(i, r.start) {
                continue;
            }
            if !order.contains(&r.url) {
                order.push(r.url.clone());
            }
            found.push((r.url.clone(), i, r.start, r.end));
        }
    }
    let digits = order.len().to_string().len();
    found
        .into_iter()
        .map(|(url, line, start, end)| {
            let n = order.iter().position(|u| *u == url).unwrap_or(0) + 1;
            Hint {
                label: format!("{n:0digits$}"),
                url,
                line,
                start,
                end,
            }
        })
        .collect()
}

/// The number of distinct links among hints.
pub fn hint_count(hints: &[Hint]) -> usize {
    let mut urls: Vec<&Arc<str>> = hints.iter().map(|h| &h.url).collect();
    urls.sort();
    urls.dedup();
    urls.len()
}

/// The status line in hint mode, read correctly for one and many links.
pub fn hint_prompt(n: usize, typed: &str) -> String {
    let digits = n.to_string().len();
    if !typed.is_empty() {
        return format!(
            "open link: {typed}{}  Esc to cancel",
            "_".repeat(digits.saturating_sub(typed.len()))
        );
    }
    if n == 1 {
        return "type 1 to open the link, Esc to cancel".to_string();
    }
    format!("type a link number ({:0digits$}-{n}), Esc to cancel", 1)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Anchor(String),
    Open(String),
    Refused { target: String, reason: String },
}

/// Local files are opened only when they are documents or images, never apps or scripts. Web
/// pages and SVG are left out (opened from `file://` they run the author's scripts), and so is
/// CSV (a cell can be a formula).
const OPEN_EXTENSIONS: [&str; 14] = [
    "md", "markdown", "mdx", "txt", "pdf", "png", "jpg", "jpeg", "gif", "webp", "json", "yaml",
    "yml", "toml",
];

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let dot = name.rfind('.')?;
    let ext = &name[dot + 1..];
    (!ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())).then(|| ext.to_lowercase())
}

/// Why a path with this extension is not opened, or None when it may be.
fn type_refusal(path: &str) -> Option<String> {
    let ext = extension(path);
    if ext.as_deref().is_some_and(|e| OPEN_EXTENSIONS.contains(&e)) {
        return None;
    }
    let reason = match ext.as_deref() {
        Some("html" | "htm" | "xhtml") => "web pages can run scripts",
        Some("svg") => "SVG files can run scripts",
        Some("csv" | "tsv") => "spreadsheet files are not opened (formulas)",
        _ => "only documents and images are opened",
    };
    Some(reason.to_string())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decoding of a path or fragment; a malformed escape is kept as it is, and so is the
/// whole string when the result is not UTF-8 (as `decodeURIComponent` failing would leave it).
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%' && i + 2 < bytes.len())
            .then(|| Some(hex(bytes[i + 1])? * 16 + hex(bytes[i + 2])?))
            .flatten();
        match escaped {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// The header fields a mail client needs (RFC 6068); anything else is dropped (some clients have
/// honoured `attach=` and attached a local file).
const MAILTO_PARAMS: [&str; 5] = ["to", "subject", "body", "cc", "bcc"];

/// A web or mail URL in its canonical form (spaces and quotes percent-encoded, host lower-cased),
/// or None when it does not parse. For mailto, only the address and the allowed parameters stay.
fn web_target(raw: &str) -> Option<String> {
    let u = url::Url::parse(raw).ok()?;
    if u.scheme() == "mailto" {
        // Split by hand: a `+` in a mailto is literal, not a space.
        let kept: Vec<&str> = u
            .query()
            .unwrap_or("")
            .split('&')
            .filter(|p| {
                MAILTO_PARAMS.contains(&p.split('=').next().unwrap_or("").to_lowercase().as_str())
            })
            .collect();
        let query = if kept.is_empty() {
            String::new()
        } else {
            format!("?{}", kept.join("&"))
        };
        return Some(format!("mailto:{}{query}", u.path()));
    }
    // An http(s) URL without a host does not parse as one.
    u.host_str()?;
    Some(u.to_string())
}

/// What a link opens: an in-page heading, a web or mail URL, or a document relative to the file.
/// One keystroke must never launch an app or a script: other schemes and file types are refused.
/// A local target is checked twice, because `open` follows symlinks: the link's own name must have
/// an allowed extension, and so must its real path, which must exist and be a regular file.
pub fn resolve_target(url: &str, doc_path: &Path) -> Target {
    if let Some(id) = url.strip_prefix('#') {
        return Target::Anchor(decode(id));
    }
    let url = if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    };
    let scheme_end = url.find(':').filter(|&i| {
        let s = &url[..i];
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    });
    if let Some(end) = scheme_end {
        let scheme = url[..end].to_lowercase();
        if !matches!(scheme.as_str(), "http" | "https" | "mailto") {
            return Target::Refused {
                target: url.clone(),
                reason: format!("{scheme}: links are not opened"),
            };
        }
        return match web_target(&url) {
            Some(safe) => Target::Open(safe),
            None => Target::Refused {
                target: url.clone(),
                reason: "malformed URL".into(),
            },
        };
    }
    let without_suffix = url.split(['?', '#']).next().unwrap_or("");
    let doc = std::path::absolute(doc_path).unwrap_or_else(|_| doc_path.to_path_buf());
    let folder = doc
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"));
    let target = normalise(&folder.join(decode(without_suffix)));
    let shown = target.to_string_lossy().into_owned();
    if let Some(reason) = type_refusal(&shown) {
        return Target::Refused {
            target: shown,
            reason,
        };
    }
    let Ok(real) = std::fs::canonicalize(&target) else {
        return Target::Refused {
            target: shown,
            reason: "target does not exist".into(),
        };
    };
    match std::fs::metadata(&real) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return Target::Refused {
                target: shown,
                reason: "not a regular file".into(),
            };
        }
        Err(_) => {
            return Target::Refused {
                target: shown,
                reason: "target does not exist".into(),
            };
        }
    }
    let real_shown = real.to_string_lossy().into_owned();
    if type_refusal(&real_shown).is_some() {
        return Target::Refused {
            target: shown,
            reason: "symlink to a file type that is not opened".into(),
        };
    }
    Target::Open(real_shown)
}

/// `a/./b/../c` as `a/c`, without touching the filesystem (as Node's `path.resolve`).
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_url(target: &str) -> bool {
    let lower = target.to_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("mailto:")
}

/// What to tell the reader is being opened. For a web URL the host comes first: a status line is
/// cut at the right, and `https://accounts.google.com/<long path>@evil.example/` must not read as
/// Google.
pub fn describe_target(target: &str) -> String {
    if !is_url(target) {
        return target.to_string();
    }
    match url::Url::parse(target) {
        Ok(u) if u.scheme() == "mailto" => format!("mail to {}", decode(u.path())),
        Ok(u) => format!("{} ({target})", u.host_str().unwrap_or("")),
        Err(_) => target.to_string(),
    }
}

/// Hand a URL or path to the desktop: `open` on macOS, `xdg-open` elsewhere, never through a
/// shell, from `/`. A URL goes to `open -u`: plain `open URL` prefers a file when the string also
/// names one relative to the working folder.
pub fn open_external(target: &str) -> std::io::Result<()> {
    let mut command = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        if is_url(target) {
            c.arg("-u");
        }
        c.arg(target);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(target);
        c
    };
    command
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Not waited for: the desktop takes as long as it takes; the child is reaped by a thread.
    let mut child = command.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_and_types_are_checked() {
        let doc = Path::new("/tmp/doc.md");
        assert_eq!(
            resolve_target("#third-section", doc),
            Target::Anchor("third-section".into())
        );
        assert_eq!(
            resolve_target("https://Example.com/a b", doc),
            Target::Open("https://example.com/a%20b".into())
        );
        assert!(matches!(
            resolve_target("file:///etc/passwd", doc),
            Target::Refused { .. }
        ));
        assert!(matches!(
            resolve_target("javascript:alert(1)", doc),
            Target::Refused { .. }
        ));
        let Target::Refused { reason, .. } = resolve_target("page.html", doc) else {
            panic!("refused")
        };
        assert_eq!(reason, "web pages can run scripts");
        assert_eq!(
            resolve_target("mailto:a@b.c?subject=hi&attach=/etc/passwd", doc),
            Target::Open("mailto:a@b.c?subject=hi".into())
        );
        assert_eq!(
            describe_target("https://example.com/x"),
            "example.com (https://example.com/x)"
        );
    }

    #[test]
    fn prompts() {
        assert_eq!(
            hint_prompt(2, ""),
            "type a link number (1-2), Esc to cancel"
        );
        assert_eq!(hint_prompt(1, ""), "type 1 to open the link, Esc to cancel");
        assert_eq!(hint_prompt(12, "0"), "open link: 0_  Esc to cancel");
    }
}
