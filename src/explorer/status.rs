// What differs from HEAD, or from an older commit picked with `B` (`d` / `D`): `git status` (or
// `git diff <commit>` and the untracked files) read as changes, each with the lines it adds and
// removes, and a file as that commit has it.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::document::read::{Regular, read_regular};
use crate::nav::diff::split_lines;

use super::commits::Commit;
use super::files::{
    FILE_LIMIT, ListError, MAX_GIT_STDERR, is_inside, read_capped_text, reap, run_git,
    run_git_in_repo, safe_git,
};

/// How a file differs from the base: modified, added, deleted, renamed.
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
    /// Its path in the base (HEAD or the picked commit), relative to the repo root, for
    /// `base_source`; None when the base has none.
    pub base_path: Option<String>,
    /// The lines it adds and removes against the base; None when not counted (a binary file, or a
    /// new one past the reading limits).
    pub lines: Option<LineCount>,
}

/// Lines added and removed against the base.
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

/// The largest file read from the base; past it the read fails and the caller says so.
const BASE_MAX_BYTES: usize = 16 * 1024 * 1024;
/// New files git does not track are counted from disk: each at most this large, and together at
/// most `NEW_FILES_MAX_BYTES`; past either they are not counted.
const NEW_FILE_MAX_BYTES: u64 = 4 * 1024 * 1024;
const NEW_FILES_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// A file with a NUL in its first bytes is binary: it has no lines to count.
const BINARY_SNIFF_BYTES: usize = 8000;

/// The revision git compares against: the picked commit's hash, else HEAD.
fn revision(since: Option<&Commit>) -> &str {
    match since {
        Some(commit) => &commit.hash,
        None => "HEAD",
    }
}

/// What differs under `root` from HEAD, or from `since` (a commit `recent_commits` listed); None
/// when `root` is not in a git work tree. Submodules are left out, and git takes no optional lock
/// and never refreshes the index, so listing never writes `.git/index`.
pub fn changed_files(
    root: &Path,
    since: Option<&Commit>,
    cancel: &AtomicBool,
) -> Result<Option<ChangeList>, ListError> {
    // Where `root` sits in the repo ("" at the top, "docs/" below it): git prints repo-relative paths.
    let Some(prefix) = run_git(root, &["rev-parse", "--show-prefix"], 1, cancel, &[0])? else {
        return Ok(None);
    };
    let prefix = prefix
        .entries
        .first()
        .map(|p| p.trim_end_matches('\n').to_string())
        .unwrap_or_default();
    // From here on `root` is in a work tree: git failing is an error, not "no repository".
    let blank_filters = blank_filter_args(root, cancel)?;
    let tracked = tracked_line_counts(root, &blank_filters, since, cancel)?;
    let (files, partial) = match since {
        None => changes_against_head(root, &blank_filters, &prefix, cancel)?,
        Some(commit) => changes_since(
            root,
            &commit.hash,
            &blank_filters,
            &prefix,
            &tracked,
            cancel,
        )?,
    };
    let files = with_line_counts(files, &tracked, &prefix, root, cancel)?;
    Ok(Some(ChangeList { files, partial }))
}

/// `git status` read as changes against HEAD, and whether the listing limit cut it short.
fn changes_against_head(
    root: &Path,
    blank_filters: &[String],
    prefix: &str,
    cancel: &AtomicBool,
) -> Result<(Vec<ChangedFile>, bool), ListError> {
    let mut args = blank_filters.to_vec();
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
    let status = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    Ok((parse_status(&status.entries, prefix), status.partial))
}

/// What differs from `hash`: the tracked files from `git diff <hash>` (the work tree against that
/// commit, staged changes included), and the untracked files as new. Whether the listing limit cut
/// either short. A file the diff calls modified that `tracked` (the `--numstat` of the same diff)
/// does not list only has a newer timestamp: with the index never refreshed, git cannot tell it is
/// the same without reading it, as `--numstat` does.
fn changes_since(
    root: &Path,
    hash: &str,
    blank_filters: &[String],
    prefix: &str,
    tracked: &HashMap<String, Option<LineCount>>,
    cancel: &AtomicBool,
) -> Result<(Vec<ChangedFile>, bool), ListError> {
    let mut args = blank_filters.to_vec();
    args.extend(
        [
            "-c",
            "diff.autoRefreshIndex=false",
            "diff",
            "--raw",
            "--no-abbrev",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=all",
            hash,
            "--",
            ".",
        ]
        .map(String::from),
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let diff = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    let untracked_args = [
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--full-name",
        "--",
        ".",
    ];
    let untracked = run_git_in_repo(root, &untracked_args, FILE_LIMIT, cancel, &[0])?;
    let since = parse_raw(&diff.entries, &untracked.entries, prefix);
    let files: Vec<ChangedFile> = since
        .files
        .into_iter()
        .filter(|f| f.kind != ChangeKind::M || tracked.contains_key(&format!("{prefix}{}", f.path)))
        .collect();
    let files = drop_touched_binaries(root, files, &since.content_only, tracked, prefix, cancel)?;
    Ok((files, diff.partial || untracked.partial))
}

/// Binary files hashed per `git hash-object` run, to stay well under the command-line limit.
const HASH_CHUNK: usize = 200;

/// `changes`, less the binary files only touched since the commit: `--numstat` lists every binary
/// file whose timestamp changed (as "-\t-"), so one whose content alone may differ
/// (`content_only`) is hashed from disk and compared with the commit's blob. A file that went away
/// since the diff, or one git cannot hash, stays listed as modified: the watcher lists again once
/// it is gone.
fn drop_touched_binaries(
    root: &Path,
    changes: Vec<ChangedFile>,
    content_only: &HashMap<String, String>,
    tracked: &HashMap<String, Option<LineCount>>,
    prefix: &str,
    cancel: &AtomicBool,
) -> Result<Vec<ChangedFile>, ListError> {
    let binary: Vec<&str> = changes
        .iter()
        .filter(|f| f.kind == ChangeKind::M && content_only.contains_key(&f.path))
        .filter(|f| matches!(tracked.get(&format!("{prefix}{}", f.path)), Some(None)))
        // Not through a link: one that replaced the file is a change of its own.
        .filter(|f| {
            std::fs::symlink_metadata(root.join(&f.path)).is_ok_and(|m| m.file_type().is_file())
        })
        .map(|f| f.path.as_str())
        .collect();
    let mut unchanged: HashSet<String> = HashSet::new();
    for chunk in binary.chunks(HASH_CHUNK) {
        let mut args = vec!["hash-object", "--no-filters", "--"];
        args.extend_from_slice(chunk);
        // Exit 128: a file went away or cannot be read (see above).
        let Some(run) = run_git(root, &args, 1, cancel, &[0])? else {
            continue;
        };
        // One hash per line, in the order of the paths.
        let on_disk = run.entries.concat();
        for (path, blob) in chunk.iter().zip(on_disk.lines()) {
            if content_only.get(*path).is_some_and(|c| c == blob) {
                unchanged.insert((*path).to_string());
            }
        }
    }
    let kept = changes
        .into_iter()
        .filter(|f| !unchanged.contains(&f.path))
        .collect();
    Ok(kept)
}

/// `-c` settings that set every filter driver git's config names to nothing. `git status` and
/// `git diff` run a clean filter on a file whose timestamp changed: a browsed repository's own
/// config must not run a program. A driver whose name holds `=` cannot be set from `-c` (git
/// splits the setting at its first `=`): such a repository is not listed at all.
fn blank_filter_args(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, ListError> {
    let mut args: Vec<String> = Vec::new();
    for name in filter_names(root, cancel)? {
        if name.contains('=') {
            return Err(ListError::Git(
                "the repository names a filter driver with \"=\" in it, which scribe cannot \
                 switch off: its changes are not listed"
                    .into(),
            ));
        }
        for part in ["clean=", "smudge=", "process=", "required=false"] {
            args.push("-c".into());
            args.push(format!("filter.{name}.{part}"));
        }
    }
    Ok(args)
}

/// The tracked files under `root` that differ from `since` (None: HEAD), by repo-relative path,
/// each with the lines it adds and removes (None for a binary file), from `git diff --numstat`;
/// none before the first commit. No diff driver, external diff or textconv the repository
/// configures is run, and the index is not refreshed (that writes `.git/index`).
fn tracked_line_counts(
    root: &Path,
    blank_filters: &[String],
    since: Option<&Commit>,
    cancel: &AtomicBool,
) -> Result<HashMap<String, Option<LineCount>>, ListError> {
    let rev = revision(since);
    // `^{commit}`: a full hash git has no object for passes a plain `--verify`.
    let commit = format!("{rev}^{{commit}}");
    let verified = run_git_in_repo(
        root,
        &["rev-parse", "--verify", "--quiet", &commit],
        1,
        cancel,
        &[0, 1],
    )?;
    if verified.code != 0 {
        if since.is_some() {
            return Err(ListError::Git(
                "the picked commit is no longer in the repository".into(),
            ));
        }
        // HEAD is unborn (no commit yet): nothing is tracked against it.
        return Ok(HashMap::new());
    }
    let mut args = blank_filters.to_vec();
    args.extend(
        [
            "-c",
            "diff.autoRefreshIndex=false",
            "diff",
            rev,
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
    let run = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    Ok(parse_numstat(&run.entries))
}

/// `git diff --numstat -z` entries ("added\tremoved\tpath"; a rename has an empty path, then its
/// old and new paths as entries of their own) as counts by repo-relative path, a rename by its
/// new one. A binary file ("-\t-") is listed with no count.
fn parse_numstat(entries: &[String]) -> HashMap<String, Option<LineCount>> {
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
        let count = match (added.parse(), removed.parse()) {
            (Ok(added), Ok(removed)) => Some(LineCount { added, removed }),
            _ => None,
        };
        counts.insert(path, count);
    }
    counts
}

/// The changes with their line counts: from `tracked` (by repo path), else, for a new file git
/// does not track yet, its lines read from disk.
fn with_line_counts(
    files: Vec<ChangedFile>,
    tracked: &HashMap<String, Option<LineCount>>,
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
            Some(count) => *count,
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

/// A file as HEAD, or `since` (a commit `recent_commits` listed), has it (`base_path` relative to
/// the repo root), read as a raw blob: no textconv or filters run. Err when git fails or the file
/// is larger than 16 MB.
pub fn base_source(root: &Path, since: Option<&Commit>, base_path: &str) -> Result<String, String> {
    let mut child = safe_git(root)
        .args(["cat-file", "blob"])
        .arg(format!("{}:{base_path}", revision(since)))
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
        .take(BASE_MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    if bytes.len() > BASE_MAX_BYTES || read.is_err() {
        reap(&mut child);
        // Its stderr ends with it.
        let _ = errors.join();
        return match read {
            Err(e) => Err(format!("cannot read from git: {e}")),
            Ok(_) => Err("the committed file is over 16 MB".into()),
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
    let mut by_path: BTreeMap<String, ChangedFile> = BTreeMap::new();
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
        let Some((change_path, kind, base_path)) = classify(x, y, &repo_path, old_path.as_deref())
        else {
            continue;
        };
        add_change(&mut by_path, &change_path, kind, base_path, prefix);
    }
    by_path.into_values().collect()
}

/// A diff against a commit as changes, and the files whose content alone may differ from it.
struct SinceDiff {
    files: Vec<ChangedFile>,
    /// Modified with the same regular-file mode it had: its blob in the commit, by its path under
    /// the browsed folder.
    content_only: HashMap<String, String>,
}

/// `git diff --raw --no-abbrev -z` entries (":old_mode new_mode old_blob new_blob letter", then its
/// path; a rename or copy's letter carries a score and is followed by the old path and the new
/// one), then the untracked files (`ls-files --others --full-name`, all new), as changes against
/// the commit diffed under `prefix` (see `parse_status`).
fn parse_raw(entries: &[String], untracked: &[String], prefix: &str) -> SinceDiff {
    let mut by_path: BTreeMap<String, ChangedFile> = BTreeMap::new();
    let mut content_only = HashMap::new();
    let mut i = 0;
    while i < entries.len() {
        let header: Vec<&str> = entries[i].trim_start_matches(':').split(' ').collect();
        i += 1;
        let [old_mode, new_mode, old_blob, _new_blob, status] = header[..] else {
            continue;
        };
        let letter = status.chars().next();
        if matches!(letter, Some('R' | 'C')) {
            // Cut off by the listing limit before its paths.
            let (Some(old), Some(new)) = (entries.get(i), entries.get(i + 1)) else {
                break;
            };
            i += 2;
            // A copy leaves the original in place: the copy is new.
            let (kind, base_path) = if letter == Some('R') {
                (ChangeKind::R, Some(old.clone()))
            } else {
                (ChangeKind::A, None)
            };
            add_change(&mut by_path, new, kind, base_path, prefix);
            continue;
        }
        let Some(path) = entries.get(i) else { break };
        i += 1;
        let (kind, base_path) = match letter {
            Some('A') => (ChangeKind::A, None),
            Some('D') => (ChangeKind::D, Some(path.clone())),
            // Modified, its type changed (a file became a link), or unmerged.
            Some('M' | 'T' | 'U') => (ChangeKind::M, Some(path.clone())),
            _ => continue,
        };
        let regular = matches!(old_mode, "100644" | "100755");
        if letter == Some('M')
            && regular
            && old_mode == new_mode
            && let Some(under_root) = path.strip_prefix(prefix)
        {
            content_only.insert(under_root.to_string(), old_blob.to_string());
        }
        add_change(&mut by_path, path, kind, base_path, prefix);
    }
    for path in untracked {
        add_change(&mut by_path, path, ChangeKind::A, None, prefix);
    }
    SinceDiff {
        files: by_path.into_values().collect(),
        content_only,
    }
}

/// List a change at its repo-relative `change_path`, when that is a file under `prefix` made of
/// plain names. A file deleted from the index but still on disk (`git rm --cached`) is listed
/// once deleted and once untracked: together they are one modified file.
fn add_change(
    by_path: &mut BTreeMap<String, ChangedFile>,
    change_path: &str,
    kind: ChangeKind,
    base_path: Option<String>,
    prefix: &str,
) {
    let Some(path) = change_path.strip_prefix(prefix) else {
        return;
    };
    // A nested repo is listed as its folder, with a trailing slash: not a file.
    if path.ends_with('/') || !is_inside(path) {
        return;
    }
    if let Some(earlier) = by_path.get_mut(path)
        && earlier.kind == ChangeKind::D
        && kind == ChangeKind::A
    {
        earlier.kind = ChangeKind::M;
        return;
    }
    let file = ChangedFile {
        path: path.to_string(),
        kind,
        base_path,
        lines: None,
    };
    by_path.insert(path.to_string(), file);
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
            .map(|f| (f.path.as_str(), f.kind, f.base_path.as_deref()))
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
    fn numstat_counts_by_path_a_rename_by_its_new_path_and_lists_binary_uncounted() {
        let counts = parse_numstat(&entries(&[
            "3\t1\tdocs/a.md",
            "2\t0\t",
            "docs/old.md",
            "docs/new.md",
            "-\t-\tlogo.png",
        ]));
        let count = |added, removed| Some(Some(LineCount { added, removed }));
        assert_eq!(counts.get("docs/a.md").copied(), count(3, 1));
        assert_eq!(counts.get("docs/new.md").copied(), count(2, 0));
        assert_eq!(counts.get("logo.png").copied(), Some(None));
        assert_eq!(counts.len(), 3);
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
        let list = changed_files(&dir, None, &AtomicBool::new(false)).unwrap();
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
        let list = changed_files(&dir, None, &AtomicBool::new(false))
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
    fn a_diff_against_a_commit_becomes_changes_with_untracked_files_new() {
        let header = |modes: &str, blob: char, letter: &str| {
            format!(
                ":{modes} {} {} {letter}",
                blob.to_string().repeat(40),
                "0".repeat(40)
            )
        };
        let diff = parse_raw(
            &[
                header("100644 100644", 'a', "M"),
                "docs/a.md".into(),
                header("100644 100644", 'b', "R087"),
                "docs/old.md".into(),
                "docs/b.md".into(),
                header("100644 100644", 'c', "C100"),
                "docs/a.md".into(),
                "docs/copy.md".into(),
                header("100644 000000", 'd', "D"),
                "docs/gone.md".into(),
                header("100644 120000", 'e', "T"),
                "docs/link.md".into(),
                header("100644 100755", 'f', "M"),
                "docs/run.sh".into(),
                header("000000 100644", '0', "A"),
                "other/x.md".into(),
                header("100644 000000", '1', "D"),
                "docs/kept.md".into(),
            ],
            &entries(&["docs/new.md", "docs/kept.md", "docs/nested/", "other/y.md"]),
            "docs/",
        );
        let got: Vec<(&str, ChangeKind, Option<&str>)> = diff
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.base_path.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("a.md", ChangeKind::M, Some("docs/a.md")),
                ("b.md", ChangeKind::R, Some("docs/old.md")),
                ("copy.md", ChangeKind::A, None),
                ("gone.md", ChangeKind::D, Some("docs/gone.md")),
                // Deleted from the index, still on disk (`git rm --cached`): modified.
                ("kept.md", ChangeKind::M, Some("docs/kept.md")),
                ("link.md", ChangeKind::M, Some("docs/link.md")),
                ("new.md", ChangeKind::A, None),
                ("run.sh", ChangeKind::M, Some("docs/run.sh")),
            ]
        );
        // Only a.md may differ by content alone: not a type, mode or index change.
        let content_only: Vec<(&str, &str)> = diff
            .content_only
            .iter()
            .map(|(path, blob)| (path.as_str(), blob.as_str()))
            .collect();
        assert_eq!(content_only, [("a.md", "a".repeat(40).as_str())]);
    }

    #[test]
    fn lists_and_reads_what_changed_since_an_older_commit() {
        let dir = std::env::temp_dir().join(format!("scribe-since-{}", std::process::id()));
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
        std::fs::write(dir.join("edited.md"), "a\nb\n").unwrap();
        std::fs::write(dir.join("gone.md"), "x\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        // Committed after the start: listed as if it were still uncommitted.
        std::fs::write(dir.join("edited.md"), "a\nB\n").unwrap();
        std::fs::write(dir.join("committed.md"), "1\n2\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "agent work"]);
        std::fs::remove_file(dir.join("gone.md")).unwrap();
        std::fs::write(dir.join("untracked.md"), "u\n").unwrap();
        let commits = crate::explorer::commits::recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let start = &commits[1];
        assert_eq!(start.subject, "start");
        let list = changed_files(&dir, Some(start), &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let got: Vec<(&str, ChangeKind, Option<LineCount>)> = list
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.lines))
            .collect();
        let count = |added, removed| Some(LineCount { added, removed });
        assert_eq!(
            got,
            [
                ("committed.md", ChangeKind::A, count(2, 0)),
                ("edited.md", ChangeKind::M, count(1, 1)),
                ("gone.md", ChangeKind::D, count(0, 1)),
                ("untracked.md", ChangeKind::A, count(1, 0)),
            ]
        );
        assert_eq!(
            base_source(&dir, Some(start), "edited.md").unwrap(),
            "a\nb\n"
        );
        assert_eq!(base_source(&dir, None, "edited.md").unwrap(), "a\nB\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listing_never_writes_the_index_or_runs_a_hook() {
        let dir = std::env::temp_dir().join(format!("scribe-hook-{}", std::process::id()));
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
        std::fs::write(dir.join("same.md"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        std::fs::write(dir.join("later.md"), "b\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "later"]);
        let marker = dir.join("ran");
        let hook = dir.join(".git/hooks/post-index-change");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Same content, a newer timestamp: refreshing the index would write it, running the hook.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("same.md"), "a\n").unwrap();
        let index_time = || {
            std::fs::metadata(dir.join(".git/index"))
                .unwrap()
                .modified()
                .unwrap()
        };
        let before = index_time();
        let commits = crate::explorer::commits::recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let since = changed_files(&dir, Some(&commits[1]), &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let head = changed_files(&dir, None, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert!(!marker.exists(), "a hook ran");
        assert_eq!(index_time(), before, "the index was written");
        let paths: Vec<&str> = since.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["later.md"], "a file only touched is not a change");
        assert!(head.files.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_binary_file_only_touched_since_a_commit_is_not_a_change() {
        let dir = std::env::temp_dir().join(format!("scribe-touched-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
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
        // A name that would be a pattern if git read it as one.
        let touched = "sub/logo[1]*.png";
        std::fs::write(dir.join(touched), b"\x00png").unwrap();
        std::fs::write(dir.join("sub/edited.bin"), b"\x00old").unwrap();
        // Same bytes, but its mode, type or index entry changes: each still a change.
        for name in ["mode.bin", "linked.bin", "untracked.bin"] {
            std::fs::write(dir.join("sub").join(name), b"\x00same").unwrap();
        }
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        git(&["commit", "-q", "--allow-empty", "-m", "later"]);
        // Same bytes, a newer timestamp; the index is never refreshed, so git cannot tell.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join(touched), b"\x00png").unwrap();
        std::fs::write(dir.join("sub/edited.bin"), b"\x00new").unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = dir.join("sub/mode.bin");
        std::fs::set_permissions(&mode, std::fs::Permissions::from_mode(0o755)).unwrap();
        let linked = dir.join("sub/linked.bin");
        std::fs::rename(&linked, dir.join("sub/target")).unwrap();
        std::os::unix::fs::symlink("target", &linked).unwrap();
        git(&["rm", "-q", "--cached", "sub/untracked.bin"]);
        let commits = crate::explorer::commits::recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        // Listed from below the top, as a browsed subfolder is.
        let list = changed_files(&dir.join("sub"), Some(&commits[1]), &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let got: Vec<(&str, ChangeKind, Option<LineCount>)> = list
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.kind, f.lines))
            .collect();
        assert_eq!(
            got,
            [
                ("edited.bin", ChangeKind::M, None),
                ("linked.bin", ChangeKind::M, None),
                ("mode.bin", ChangeKind::M, None),
                ("target", ChangeKind::A, None),
                ("untracked.bin", ChangeKind::M, None),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_commit_gone_from_the_repository_and_an_empty_one_say_so() {
        let dir = std::env::temp_dir().join(format!("scribe-gone-commit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let cancel = AtomicBool::new(false);
        let commits = crate::explorer::commits::recent_commits(&dir, &cancel);
        assert!(matches!(commits, Err(ListError::Git(m)) if m == "no commits yet"));
        let gone = Commit {
            hash: "0".repeat(39) + "1",
            when: String::new(),
            subject: String::new(),
        };
        let listed = changed_files(&dir, Some(&gone), &cancel);
        assert!(
            matches!(listed, Err(ListError::Git(m)) if m.contains("no longer in the repository"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn git_failing_in_a_repository_says_why_rather_than_no_repository() {
        let dir = std::env::temp_dir().join(format!("scribe-unreadable-{}", std::process::id()));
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
        let file = dir.join("u.md");
        std::fs::write(&file, "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "start"]);
        // A newer timestamp, and git cannot read it to tell whether it changed.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&file, "a\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let listed = changed_files(&dir, None, &AtomicBool::new(false));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let Err(ListError::Git(message)) = listed else {
            panic!("listed: {listed:?}");
        };
        assert!(message.starts_with("git diff failed: "), "{message}");
        assert!(message.contains("u.md"), "{message}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_filter_driver_that_cannot_be_switched_off_stops_the_listing() {
        let dir = std::env::temp_dir().join(format!("scribe-eqfilter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "{args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "filter.a=b.clean", "cat"]);
        let result = changed_files(&dir, None, &AtomicBool::new(false));
        assert!(matches!(result, Err(ListError::Git(m)) if m.contains("filter driver")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn added_then_deleted_is_no_change_and_rm_cached_is_modified() {
        assert!(parse_status(&entries(&["AD x.md"]), "").is_empty());
        let files = parse_status(&entries(&["D  x.md", "?? x.md"]), "");
        assert_eq!(files[0].kind, ChangeKind::M);
    }
}
