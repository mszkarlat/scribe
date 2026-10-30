// The content search (`/` in the explorer, `s`): `git grep` counting the matching lines of each
// file under the browsed folder.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::files::{FILE_LIMIT, ListError, is_inside, run_git};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepHit {
    /// Relative to the browsed folder, `/`-separated.
    pub path: String,
    /// Lines in the file that contain the text.
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepResult {
    /// In git's order (by path).
    pub hits: Vec<GrepHit>,
    /// The listing limit was reached: more files match than listed.
    pub partial: bool,
}

/// Files under `root` containing `text` (plain text, ignoring case), tracked or untracked but not
/// ignored; None when `root` is not in a git work tree.
pub fn grep_files(
    root: &Path,
    text: &str,
    cancel: &AtomicBool,
) -> Result<Option<GrepResult>, ListError> {
    let args = [
        // Outside a work tree git would otherwise search the folder without git's file list.
        "-c",
        "grep.fallbackToNoIndex=false",
        "grep",
        // The user's git config must not colour the paths, or make them repo-relative.
        "--no-color",
        "--no-full-name",
        "--untracked",
        "-z",
        "--count",
        "-I",
        "--fixed-strings",
        "--ignore-case",
        "-e",
        text,
    ];
    // Exit 1: nothing matched.
    let Some(run) = run_git(root, &args, FILE_LIMIT, cancel, &[0, 1])? else {
        return Ok(None);
    };
    Ok(Some(GrepResult {
        hits: parse_grep_counts(&run.entries),
        partial: run.partial,
    }))
}

/// `git grep -z --count` output split on NUL: "path", then "count\npath" for every file after the
/// first, and "count\n" last. A path may hold a newline; a count never does, so each entry is cut
/// at its first one.
pub fn parse_grep_counts(entries: &[String]) -> Vec<GrepHit> {
    let mut hits = Vec::new();
    let mut path = entries.first().cloned();
    for entry in entries.iter().skip(1) {
        let (count, next) = match entry.find('\n') {
            Some(newline) => (&entry[..newline], Some(entry[newline + 1..].to_string())),
            None => (entry.as_str(), None),
        };
        if let Some(p) = path.filter(|p| is_inside(p)) {
            hits.push(GrepHit {
                path: p,
                count: count.parse().unwrap_or(0),
            });
        }
        path = next;
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_follow_their_paths() {
        let entries: Vec<String> = ["a.md", "3\nsub/b.md", "1\n"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            parse_grep_counts(&entries),
            [
                GrepHit {
                    path: "a.md".into(),
                    count: 3
                },
                GrepHit {
                    path: "sub/b.md".into(),
                    count: 1
                }
            ]
        );
    }
}
