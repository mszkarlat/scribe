// What differs from HEAD (`d` / `D`): `git status` read as changes against HEAD, each with the
// lines it adds and removes, and a file as HEAD has it.
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::document::read::{Regular, read_regular};
use crate::nav::diff::split_lines;

use super::files::{
    FILE_LIMIT, ListError, MAX_GIT_STDERR, is_inside, read_capped_text, reap, run_git, safe_git,
};

/// How a file differs from HEAD: modified, added, deleted, renamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    M,
    A,
    D,
    R,
}

impl ChangeKind {
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::M => "M",
            ChangeKind::A => "A",
            ChangeKind::D => "D",
            ChangeKind::R => "R",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relative to the browsed folder, `/`-separated.
    pub path: String,
    pub kind: ChangeKind,
    /// Its path in HEAD, relative to the repo root (for `git show HEAD:<path>`); None when HEAD
    /// has none.
    pub head_path: Option<String>,
    /// The lines it adds and removes against HEAD; None when not counted (a binary file, or a new
    /// one past the reading limits).
    pub lines: Option<LineCount>,
}

/// Lines added and removed against HEAD.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineCount {
    pub added: usize,
    pub removed: usize,
}

impl LineCount {
    pub fn plus(self, other: LineCount) -> LineCount {
        LineCount {
            added: self.added + other.added,
            removed: self.removed + other.removed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeList {
    /// Sorted by path.
    pub files: Vec<ChangedFile>,
    /// The listing limit was reached: there are more changes than listed.
    pub partial: bool,
}

/// The largest file read from HEAD; past it the read fails and the caller says so.
const HEAD_MAX_BYTES: usize = 16 * 1024 * 1024;
/// New files git does not track are counted from disk: each at most this large, and together at
/// most `NEW_FILES_MAX_BYTES`; past either they are not counted.
const NEW_FILE_MAX_BYTES: u64 = 4 * 1024 * 1024;
const NEW_FILES_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// A file with a NUL in its first bytes is binary: it has no lines to count.
const BINARY_SNIFF_BYTES: usize = 8000;

/// What differs from HEAD under `root`; None when `root` is not in a git work tree. Submodules are
/// left out, and git takes no optional lock, so listing never writes `.git/index`.
pub fn changed_files(root: &Path, cancel: &AtomicBool) -> Result<Option<ChangeList>, ListError> {
    // Where `root` sits in the repo ("" at the top, "docs/" below it): status paths are repo-relative.
    let Some(prefix) = run_git(root, &["rev-parse", "--show-prefix"], 1, cancel, &[0])? else {
        return Ok(None);
    };
    let prefix = prefix
        .entries
        .first()
        .map(|p| p.trim_end_matches('\n').to_string())
        .unwrap_or_default();
    let blank_filters = blank_filter_args(root, cancel)?;
    let mut args = blank_filters.clone();
    args.extend(
        [
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--",
            ".",
        ]
        .map(String::from),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(status) = run_git(root, &args, FILE_LIMIT, cancel, &[0])? else {
        return Ok(None);
    };
    let files = parse_status(&status.entries, &prefix);
    let tracked = tracked_line_counts(root, &blank_filters, cancel)?;
    let files = with_line_counts(files, &tracked, &prefix, root, cancel)?;
    Ok(Some(ChangeList {
        files,
        partial: status.partial,
    }))
}

/// `-c` settings that set every filter driver git's config names to nothing. `git status` and
/// `git diff` run a clean filter on a file whose timestamp changed: a browsed repository's own
/// config must not run a program.
fn blank_filter_args(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, ListError> {
    let mut args: Vec<String> = Vec::new();
    for name in filter_names(root, cancel)? {
        for part in ["clean=", "smudge=", "process=", "required=false"] {
            args.push("-c".into());
            args.push(format!("filter.{name}.{part}"));
        }
    }
    Ok(args)
}

/// The lines each tracked file under `root` adds and removes against HEAD, by repo-relative path
/// (`git diff --numstat`); none before the first commit. No diff driver, external diff or
/// textconv the repository configures is run.
fn tracked_line_counts(
    root: &Path,
    blank_filters: &[String],
    cancel: &AtomicBool,
) -> Result<HashMap<String, LineCount>, ListError> {
    // Exit 1: HEAD is unborn (no commit yet), so nothing is tracked against it.
    let head = run_git(
        root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        1,
        cancel,
        &[0, 1],
    )?;
    if head.is_none_or(|run| run.code != 0) {
        return Ok(HashMap::new());
    }
    let mut args = blank_filters.to_vec();
    args.extend(
        [
            "diff",
            "HEAD",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=all",
            "--",
            ".",
        ]
        .map(String::from),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(run) = run_git(root, &args, FILE_LIMIT, cancel, &[0])? else {
        return Err(ListError::Git("git diff found no repository".into()));
    };
    Ok(parse_numstat(&run.entries))
}

/// `git diff --numstat -z` entries ("added\tremoved\tpath"; a rename has an empty path, then its
/// old and new paths as entries of their own) as counts by repo-relative path, a rename by its
/// new one. A binary file ("-\t-") has no count.
fn parse_numstat(entries: &[String]) -> HashMap<String, LineCount> {
    let mut counts = HashMap::new();
    let mut i = 0;
    while i < entries.len() {
        let entry = &entries[i];
        i += 1;
        let mut fields = entry.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            // Cut off by the listing limit before its new path.
            let Some(new_path) = entries.get(i + 1) else {
                break;
            };
            i += 2;
            new_path.clone()
        } else {
            path.to_string()
        };
        let (Ok(added), Ok(removed)) = (added.parse(), removed.parse()) else {
            continue;
        };
        counts.insert(path, LineCount { added, removed });
    }
    counts
}

/// The changes with their line counts: from `tracked` (by repo path), else, for a new file git
/// does not track yet, its lines read from disk.
fn with_line_counts(
    files: Vec<ChangedFile>,
    tracked: &HashMap<String, LineCount>,
    prefix: &str,
    root: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<ChangedFile>, ListError> {
    let mut budget = NEW_FILES_MAX_BYTES;
    let mut out = Vec::with_capacity(files.len());
    for file in files {
        if cancel.load(Ordering::SeqCst) {
            return Err(ListError::Cancelled);
        }
        let lines = match tracked.get(&format!("{prefix}{}", file.path)) {
            Some(count) => Some(*count),
            None if file.kind == ChangeKind::A => {
                new_file_lines(&root.join(&file.path), &mut budget)
            }
            None => None,
        };
        out.push(ChangedFile { lines, ..file });
    }
    Ok(out)
}

/// A new file's lines, all added: read from disk only when it is a regular, non-binary file within
/// the limits, its size taken from `budget`. Not counted otherwise: it is left out of the totals,
/// as git leaves out a binary file.
fn new_file_lines(path: &Path, budget: &mut u64) -> Option<LineCount> {
    if *budget == 0 {
        return None;
    }
    let max = NEW_FILE_MAX_BYTES.min(*budget);
    let Ok(Regular::Text { source, size }) = read_regular(path, max) else {
        return None;
    };
    *budget = budget.saturating_sub(size);
    let sniff = &source.as_bytes()[..source.len().min(BINARY_SNIFF_BYTES)];
    if sniff.contains(&0) {
        return None;
    }
    Some(LineCount {
        added: split_lines(&source).len(),
        removed: 0,
    })
}

/// The filter drivers git's config names (`filter.<name>.<setting>`), from every config file
/// git reads; reading the config runs nothing.
fn filter_names(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, ListError> {
    let args = ["config", "-z", "--name-only", "--get-regexp", "^filter\\."];
    // Exit 1: no filter is configured.
    let Some(run) = run_git(root, &args, FILE_LIMIT, cancel, &[0, 1])? else {
        return Ok(Vec::new());
    };
    Ok(parse_filter_names(&run.entries))
}

/// `filter.<name>.<setting>` keys as driver names, each once. A name may itself hold dots.
fn parse_filter_names(keys: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for key in keys {
        let Some(rest) = key.strip_prefix("filter.") else {
            continue;
        };
        let Some((name, _)) = rest.rsplit_once('.') else {
            continue;
        };
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// A file as HEAD has it (`head_path` relative to the repo root), read as a raw blob: no textconv
/// or filters run. Err when git fails or the file is larger than 16 MB.
pub fn head_source(root: &Path, head_path: &str) -> Result<String, String> {
    let mut child = safe_git(root)
        .args(["cat-file", "blob"])
        .arg(format!("HEAD:{head_path}"))
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        reap(&mut child);
        return Err("git has no output pipes".into());
    };
    let errors = std::thread::spawn(move || read_capped_text(stderr, MAX_GIT_STDERR));
    // One byte past the cap tells a file over it from one exactly at it, without reading it all.
    let mut bytes = Vec::new();
    let read = stdout
        .take(HEAD_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    if bytes.len() > HEAD_MAX_BYTES || read.is_err() {
        reap(&mut child);
        // Its stderr ends with it.
        let _ = errors.join();
        return match read {
            Err(e) => Err(format!("cannot read from git: {e}")),
            Ok(_) => Err("the file in HEAD is over 16 MB".into()),
        };
    }
    let status = child.wait().map_err(|e| format!("cannot run git: {e}"))?;
    let stderr_text = match errors.join() {
        Ok(Ok(text)) => text,
        Ok(Err(e)) => format!("cannot read git's errors: {e}"),
        Err(_) => "reading git's errors failed".to_string(),
    };
    if !status.success() {
        return Err(stderr_text.trim().to_string());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// `git status --porcelain -z` entries ("XY path", a rename or copy followed by its old path as its
/// own entry) as changes against HEAD under `prefix`, the browsed folder's repo-relative path with
/// a trailing slash ("" at the top). Changes that leave nothing different from HEAD are dropped.
pub fn parse_status(entries: &[String], prefix: &str) -> Vec<ChangedFile> {
    let mut by_path: std::collections::BTreeMap<String, ChangedFile> =
        std::collections::BTreeMap::new();
    let mut i = 0;
    while i < entries.len() {
        let entry = &entries[i];
        i += 1;
        let mut chars = entry.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else {
            continue;
        };
        let repo_path = entry.get(3..).unwrap_or("").to_string();
        let mut old_path: Option<String> = None;
        // Renamed or copied in the index (x), or in the work tree (y: moved, added with `git add -N`).
        if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            // Cut off by the listing limit before its old path.
            let Some(old) = entries.get(i) else { break };
            old_path = Some(old.clone());
            i += 1;
        }
        let Some((change_path, kind, head_path)) = classify(x, y, &repo_path, old_path.as_deref())
        else {
            continue;
        };
        let Some(path) = change_path.strip_prefix(prefix) else {
            continue;
        };
        if !path.ends_with('/') && !is_inside(path) {
            continue;
        }
        // A nested repo is listed as its folder, with a trailing slash: not a file.
        if path.is_empty() || path.ends_with('/') {
            continue;
        }
        let file = ChangedFile {
            path: path.to_string(),
            kind,
            head_path,
            lines: None,
        };
        // Deleted from the index but still on disk (`git rm --cached`): listed again as untracked.
        if let Some(earlier) = by_path.get_mut(path)
            && earlier.kind == ChangeKind::D
            && kind == ChangeKind::A
        {
            earlier.kind = ChangeKind::M;
            continue;
        }
        by_path.insert(path.to_string(), file);
    }
    by_path.into_values().collect()
}

/// One status entry as a change against HEAD: its repo-relative path, kind and HEAD path; None
/// when nothing differs.
fn classify(
    x: char,
    y: char,
    repo_path: &str,
    old_path: Option<&str>,
) -> Option<(String, ChangeKind, Option<String>)> {
    let modified = || {
        Some((
            repo_path.to_string(),
            ChangeKind::M,
            Some(repo_path.to_string()),
        ))
    };
    let added = || Some((repo_path.to_string(), ChangeKind::A, None));
    let deleted = || {
        Some((
            repo_path.to_string(),
            ChangeKind::D,
            Some(repo_path.to_string()),
        ))
    };
    match (x, y) {
        ('?', '?') => return added(),
        // Merge conflicts, HEAD being "us": HEAD has the file unless we never had it (UA) or deleted it (DU).
        ('D', 'D') => return deleted(),
        ('A', 'A') | ('A', 'U') | ('U', 'D') | ('U', 'U') => return modified(),
        ('U', 'A') | ('D', 'U') => return added(),
        _ => {}
    }
    if let Some(old) = old_path {
        let copied = x == 'C' || y == 'C';
        // Renamed, then deleted on disk: what HEAD had is gone. Copied, then deleted: nothing differs.
        if y == 'D' {
            return if copied {
                None
            } else {
                Some((old.to_string(), ChangeKind::D, Some(old.to_string())))
            };
        }
        // A copy leaves the original in place: the copy is new.
        if copied {
            return added();
        }
        return Some((repo_path.to_string(), ChangeKind::R, Some(old.to_string())));
    }
    // Added in the index (x) or with `git add -N` (y); then deleted on disk: nothing differs.
    if x == 'A' || y == 'A' {
        return if y == 'D' { None } else { added() };
    }
    if x == 'D' || y == 'D' {
        return deleted();
    }
    modified()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn entries(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn statuses_become_changes_against_head() {
        let files = parse_status(
            &entries(&[
                " M docs/a.md",
                "?? docs/new.md",
                "R  docs/b.md",
                "docs/old.md",
                " D docs/gone.md",
                "?? other/x.md",
            ]),
            "docs/",
        );
        let got: Vec<(&str, ChangeKind, Option<&str>)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.head_path.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("a.md", ChangeKind::M, Some("docs/a.md")),
                ("b.md", ChangeKind::R, Some("docs/old.md")),
                ("gone.md", ChangeKind::D, Some("docs/gone.md")),
                ("new.md", ChangeKind::A, None),
            ]
        );
    }

    #[test]
    fn numstat_counts_by_path_a_rename_by_its_new_path_and_binary_uncounted() {
        let counts = parse_numstat(&entries(&[
            "3\t1\tdocs/a.md",
            "2\t0\t",
            "docs/old.md",
            "docs/new.md",
            "-\t-\tlogo.png",
        ]));
        assert_eq!(
            counts.get("docs/a.md"),
            Some(&LineCount {
                added: 3,
                removed: 1
            })
        );
        assert_eq!(
            counts.get("docs/new.md"),
            Some(&LineCount {
                added: 2,
                removed: 0
            })
        );
        assert_eq!(counts.len(), 2);
    }

    #[test]
    fn filter_names_come_from_their_keys() {
        assert_eq!(
            parse_filter_names(&entries(&[
                "filter.lfs.clean",
                "filter.lfs.process",
                "filter.a.b.smudge"
            ])),
            ["lfs", "a.b"]
        );
    }

    #[test]
    fn a_browsed_repository_cannot_run_its_filters_through_status() {
        let dir = std::env::temp_dir().join(format!("scribe-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "{args:?}");
        };
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        std::fs::write(dir.join(".gitattributes"), "* filter=evil diff=evil\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        let marker = dir.join("ran");
        git(&[
            "config",
            "filter.evil.process",
            &format!("touch {}", marker.display()),
        ]);
        git(&[
            "config",
            "filter.evil.clean",
            &format!("touch {}; cat", marker.display()),
        ]);
        // The line counts' `git diff` must not run the repository's diff drivers either.
        for setting in ["diff.evil.command", "diff.evil.textconv", "diff.external"] {
            git(&[
                "config",
                setting,
                &format!("touch {}; cat", marker.display()),
            ]);
        }
        // Same content, a newer timestamp: git must look at the file again. A change to diff.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        std::fs::write(dir.join(".gitattributes"), "* filter=evil diff=evil\n#\n").unwrap();
        let list = changed_files(&dir, &AtomicBool::new(false)).unwrap();
        assert!(!marker.exists(), "a filter or diff driver ran");
        assert!(list.is_some_and(|l| l.files.iter().any(|f| f.lines.is_some())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_carry_the_lines_they_add_and_remove() {
        let dir = std::env::temp_dir().join(format!("scribe-numstat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "{args:?}");
        };
        std::fs::write(dir.join("edited.md"), "a\nb\nc\n").unwrap();
        std::fs::write(dir.join("gone.md"), "x\ny\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        std::fs::write(dir.join("edited.md"), "a\nB\nc\nd\n").unwrap();
        std::fs::remove_file(dir.join("gone.md")).unwrap();
        std::fs::write(dir.join("new.md"), "1\n2\n3\n").unwrap();
        std::fs::write(dir.join("blob.bin"), b"\0\x01").unwrap();
        let list = changed_files(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let got: Vec<(&str, Option<LineCount>)> = list
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.lines))
            .collect();
        let count = |added, removed| Some(LineCount { added, removed });
        assert_eq!(
            got,
            [
                ("blob.bin", None),
                ("edited.md", count(2, 1)),
                ("gone.md", count(0, 2)),
                ("new.md", count(3, 0)),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn added_then_deleted_is_no_change_and_rm_cached_is_modified() {
        assert!(parse_status(&entries(&["AD x.md"]), "").is_empty());
        let files = parse_status(&entries(&["D  x.md", "?? x.md"]), "");
        assert_eq!(files[0].kind, ChangeKind::M);
    }
}
