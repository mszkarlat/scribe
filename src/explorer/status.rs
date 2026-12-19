// What differs in `c` / `d`: from HEAD (`git status`), from an older revision picked with `b`
// (`git diff <base>` and the untracked files), or between two revisions (`git diff <base> <tip>`),
// read as changes, each with the lines it adds and removes; and a file as a revision has it.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::document::read::{Regular, read_regular};
use crate::nav::diff::split_lines;

use super::commits::{Span, is_empty_tree};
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
    /// Its path in the base (HEAD or the picked revision), relative to the repo root, for
    /// `base_source`; None when the base has none.
    pub base_path: Option<String>,
    /// Its path relative to the repo root, as the newer side has it (the base's, once deleted):
    /// where a picked commit's copy is read from.
    pub repo_path: String,
    /// The lines it adds and removes against the base; None when not counted (a binary file, or a
    /// new one past the reading limits).
    pub lines: Option<LineCount>,
}

/// Each tracked file's lines added and removed against the base, by repo-relative path (None:
/// binary).
type LineCounts = HashMap<String, Option<LineCount>>;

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

/// Which files a changes listing covers: every file under the browsed folder, or some, relative
/// to it and `/`-separated (a folder covers everything under it). Never an empty set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pathspec {
    All,
    Paths(BTreeSet<String>),
}

/// Past this many paths a listing covers every file: one run is as cheap, and the command line
/// stays short.
const MAX_PATHS: usize = 100;

impl Pathspec {
    /// What either covers.
    pub fn merge(self, other: Pathspec) -> Pathspec {
        let (Pathspec::Paths(mut paths), Pathspec::Paths(more)) = (self, other) else {
            return Pathspec::All;
        };
        paths.extend(more);
        if paths.len() > MAX_PATHS {
            return Pathspec::All;
        }
        Pathspec::Paths(paths)
    }

    /// Whether the file at `path` (relative, as `ChangedFile::path`) is covered.
    pub fn covers(&self, path: &str) -> bool {
        let Pathspec::Paths(paths) = self else {
            return true;
        };
        paths.iter().any(|p| {
            path.strip_prefix(p.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }

    /// The pathspec git gets after `--`: literal, so a name holding `*` is no pattern.
    fn args(&self) -> Vec<String> {
        match self {
            Pathspec::All => vec![".".to_string()],
            Pathspec::Paths(paths) => paths.iter().map(|p| format!(":(literal){p}")).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeList {
    /// The commit compared against, as a full hash; None before the first commit.
    pub base: Option<String>,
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

/// What differs under `root` across `span` (its revisions from `recent_commits`), in the files
/// `pathspec` covers; None when `root` is not in a git work tree. Submodules are left out, and git
/// takes no optional lock and never refreshes the index, so listing never writes `.git/index`.
pub fn changed_files(
    root: &Path,
    span: &Span,
    pathspec: &Pathspec,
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
    let paths = pathspec.args();
    let (base, tracked) = tracked_line_counts(root, &blank_filters, span, &paths, cancel)?;
    let (files, partial) = match (&span.base, &span.tip) {
        (None, None) => changes_against_head(root, &blank_filters, &prefix, &paths, cancel)?,
        (Some(base), None) => changes_since(
            root,
            base,
            &blank_filters,
            &prefix,
            &tracked,
            &paths,
            cancel,
        )?,
        (_, Some(tip)) => changes_between(
            root,
            span.base_rev(),
            tip,
            &blank_filters,
            &prefix,
            &paths,
            cancel,
        )?,
    };
    // Between two revisions every file is git's: none is counted from disk.
    let from_disk = span.tip.is_none();
    let files = with_line_counts(files, &tracked, &prefix, root, from_disk, cancel)?;
    Ok(Some(ChangeList {
        base,
        files,
        partial,
    }))
}

/// `git status` read as changes against HEAD, and whether the listing limit cut it short.
fn changes_against_head(
    root: &Path,
    blank_filters: &[String],
    prefix: &str,
    paths: &[String],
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
        ]
        .map(String::from),
    );
    args.extend_from_slice(paths);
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
    tracked: &LineCounts,
    paths: &[String],
    cancel: &AtomicBool,
) -> Result<(Vec<ChangedFile>, bool), ListError> {
    let args = diff_args(blank_filters, &[hash], &["--raw", "--no-abbrev"], paths);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let diff = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    let mut untracked_args = vec![
        "ls-files",
        "-z",
        "--others",
        "--exclude-standard",
        "--full-name",
        "--",
    ];
    untracked_args.extend(paths.iter().map(String::as_str));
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

/// What differs from `base` to `tip` (both revisions git printed): `git diff <base> <tip>`, two
/// trees compared, so nothing on disk is read; and whether the listing limit cut it short.
fn changes_between(
    root: &Path,
    base: &str,
    tip: &str,
    blank_filters: &[String],
    prefix: &str,
    paths: &[String],
    cancel: &AtomicBool,
) -> Result<(Vec<ChangedFile>, bool), ListError> {
    let args = diff_args(
        blank_filters,
        &[base, tip],
        &["--raw", "--no-abbrev"],
        paths,
    );
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let diff = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    let between = parse_raw(&diff.entries, &[], prefix);
    Ok((between.files, diff.partial))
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
    tracked: &LineCounts,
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
        let run = run_git_in_repo(root, &args, 1, cancel, &[0, 128])?;
        // A file went away or cannot be read (see above).
        if run.code == 128 {
            continue;
        }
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
/// splits the setting at its first `=`): such a repository is not listed at all. Nor is one
/// naming a driver in bytes that are not UTF-8: git's output is read as text, each such byte
/// becoming U+FFFD, so the setting would name another driver and leave the real one to run.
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
        // Every byte that is not UTF-8 was read as U+FFFD; a name spelled with it is refused too.
        if name.contains(char::REPLACEMENT_CHARACTER) {
            return Err(ListError::Git(
                "the repository names a filter driver that is not UTF-8, which scribe cannot \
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

/// The base of `span` as a full hash (None: HEAD), and the tracked files under `root` that differ
/// across `span`, by repo-relative path, each with the lines it adds and removes (None for a
/// binary file), from `git diff --numstat`; no base and no files before the first commit. No diff
/// driver, external diff or textconv the repository configures is run, and the index is not
/// refreshed (that writes `.git/index`).
fn tracked_line_counts(
    root: &Path,
    blank_filters: &[String],
    span: &Span,
    paths: &[String],
    cancel: &AtomicBool,
) -> Result<(Option<String>, LineCounts), ListError> {
    let rev = span.base_rev();
    let Some(hash) = verified_commit(root, rev, cancel)? else {
        if span.base.is_some() {
            return Err(ListError::Git(
                "the picked commit is no longer in the repository".into(),
            ));
        }
        // HEAD is unborn (no commit yet): nothing is tracked against it.
        return Ok((None, HashMap::new()));
    };
    if let Some(tip) = &span.tip
        && verified_commit(root, tip, cancel)?.is_none()
    {
        return Err(ListError::Git(
            "the picked commit is no longer in the repository".into(),
        ));
    }
    let mut revs = vec![rev];
    revs.extend(span.tip.as_deref());
    let args = diff_args(blank_filters, &revs, &["--numstat"], paths);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let run = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0])?;
    Ok((Some(hash), parse_numstat(&run.entries)))
}

/// The commit `rev` names, as a full hash; None when the repository has no such commit. The empty
/// tree is a tree, which git always has: itself.
fn verified_commit(
    root: &Path,
    rev: &str,
    cancel: &AtomicBool,
) -> Result<Option<String>, ListError> {
    if is_empty_tree(rev) {
        return Ok(Some(rev.to_string()));
    }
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
        return Ok(None);
    }
    let hash = verified
        .entries
        .first()
        .map(|h| h.trim_end_matches('\n').to_string());
    Ok(hash)
}

/// `git diff <revs>` under `root` in `format` (`--numstat`, `--raw`): one revision against the
/// work tree, two against each other. The safe way: every filter driver blanked, no diff driver,
/// external diff or textconv run, and the index not refreshed (that writes `.git/index`, which
/// runs a hook). Repo-relative paths, renames found, submodules left out. Limited to `paths` (git
/// pathspecs).
fn diff_args(
    blank_filters: &[String],
    revs: &[&str],
    format: &[&str],
    paths: &[String],
) -> Vec<String> {
    let mut args = blank_filters.to_vec();
    args.extend(["-c", "diff.autoRefreshIndex=false", "diff"].map(String::from));
    args.extend(format.iter().map(|f| f.to_string()));
    args.extend(
        [
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--ignore-submodules=all",
        ]
        .map(String::from),
    );
    args.extend(revs.iter().map(|r| r.to_string()));
    args.push("--".into());
    args.extend_from_slice(paths);
    args
}

/// `git diff --numstat -z` entries ("added\tremoved\tpath"; a rename has an empty path, then its
/// old and new paths as entries of their own) as counts by repo-relative path, a rename by its
/// new one. A binary file ("-\t-") is listed with no count.
fn parse_numstat(entries: &[String]) -> LineCounts {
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
/// does not track yet, its lines read from disk (`from_disk`: the newer side is the work tree).
fn with_line_counts(
    files: Vec<ChangedFile>,
    tracked: &LineCounts,
    prefix: &str,
    root: &Path,
    from_disk: bool,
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
            None if from_disk && file.kind == ChangeKind::A => {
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
/// git reads; reading the config runs nothing. A list cut short (past `FILE_LIMIT` keys or the
/// byte cap) may leave a driver out, one that would then run: such a repository is not listed.
fn filter_names(root: &Path, cancel: &AtomicBool) -> Result<Vec<String>, ListError> {
    let args = ["config", "-z", "--name-only", "--get-regexp", "^filter\\."];
    // Exit 1: no filter is configured.
    let run = run_git_in_repo(root, &args, FILE_LIMIT, cancel, &[0, 1])?;
    if run.partial {
        return Err(ListError::Git(
            "the repository names more filter drivers than scribe can read to switch off: its \
             changes are not listed"
                .into(),
        ));
    }
    Ok(parse_filter_names(&run.entries))
}

/// `filter.<name>.<setting>` keys as driver names, each once, in the order first named. A name may
/// itself hold dots. Linear: a config may name up to `FILE_LIMIT` drivers.
fn parse_filter_names(keys: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut names: Vec<String> = Vec::new();
    for key in keys {
        let Some(rest) = key.strip_prefix("filter.") else {
            continue;
        };
        let Some((name, _)) = rest.rsplit_once('.') else {
            continue;
        };
        if seen.insert(name) {
            names.push(name.to_string());
        }
    }
    names
}

/// A file as `rev` (HEAD, or a revision `recent_commits` listed) has it (`repo_path` relative to
/// the repo root), read as a raw blob: no textconv or filters run. Err when git fails or the file
/// is larger than 16 MB.
pub fn base_source(root: &Path, rev: &str, repo_path: &str) -> Result<String, String> {
    let mut child = safe_git(root)
        .args(["cat-file", "blob"])
        .arg(format!("{rev}:{repo_path}"))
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
        repo_path: change_path.to_string(),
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
    use crate::explorer::commits::{Commit, CommitRow, recent_commits, span_of};
    use crate::explorer::test_repo::{temp_repo, test_commit};

    /// The work tree against `commit`, as before a run of commits could be picked.
    fn since(commit: &Commit) -> Span {
        Span {
            base: Some(commit.hash.clone()),
            tip: None,
            label: None,
        }
    }

    #[test]
    fn lists_one_commits_changes_or_a_runs_and_reads_the_newer_side() {
        let (dir, git) = temp_repo("between");
        std::fs::write(dir.join("a.md"), "1\n").unwrap();
        std::fs::write(dir.join("b.md"), "x\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "first"]);
        std::fs::write(dir.join("a.md"), "2\n").unwrap();
        std::fs::write(dir.join("c.md"), "c\nc\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "second"]);
        git(&["rm", "-q", "b.md"]);
        git(&["commit", "-qm", "third"]);
        // Uncommitted: in no commit's changes.
        std::fs::write(dir.join("a.md"), "on disk\n").unwrap();
        std::fs::write(dir.join("untracked.md"), "u\n").unwrap();
        let rows: Vec<CommitRow> = recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap()
            .into_iter()
            .map(CommitRow::Commit)
            .collect();
        let (third, second, first) = (&rows[0], &rows[1], &rows[2]);
        let listed = |span: &Span| -> Vec<(String, ChangeKind, Option<LineCount>)> {
            changed_files(&dir, span, &Pathspec::All, &AtomicBool::new(false))
                .unwrap()
                .unwrap()
                .files
                .into_iter()
                .map(|f| (f.path, f.kind, f.lines))
                .collect()
        };
        let count = |added, removed| Some(LineCount { added, removed });
        let one = span_of(second, second);
        assert_eq!(
            listed(&one),
            [
                ("a.md".into(), ChangeKind::M, count(1, 1)),
                ("c.md".into(), ChangeKind::A, count(2, 0)),
            ]
        );
        assert_eq!(
            listed(&span_of(third, second)),
            [
                ("a.md".into(), ChangeKind::M, count(1, 1)),
                ("b.md".into(), ChangeKind::D, count(0, 1)),
                ("c.md".into(), ChangeKind::A, count(2, 0)),
            ]
        );
        // The first commit's changes are against nothing: every file new.
        assert_eq!(
            listed(&span_of(first, first)),
            [
                ("a.md".into(), ChangeKind::A, count(1, 0)),
                ("b.md".into(), ChangeKind::A, count(1, 0)),
            ]
        );
        let tip = one.tip.as_deref().unwrap();
        assert_eq!(base_source(&dir, tip, "a.md").unwrap(), "2\n");
        assert_eq!(base_source(&dir, one.base_rev(), "a.md").unwrap(), "1\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
    fn filter_names_at_the_limit_are_read_in_linear_time() {
        // Distinct names of one length sharing a long prefix: a scan of the names found so far
        // per key took about a minute here, even optimized.
        let keys: Vec<String> = (0..FILE_LIMIT)
            .map(|i| format!("filter.{}{i:06}.clean", "p".repeat(32)))
            .collect();
        let start = std::time::Instant::now();
        let names = parse_filter_names(&keys);
        assert_eq!(names.len(), FILE_LIMIT);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn a_browsed_repository_cannot_run_its_filters_through_status() {
        let (dir, git) = temp_repo("filter");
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
        let list = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(!marker.exists(), "a filter or diff driver ran");
        assert!(list.is_some_and(|l| l.files.iter().any(|f| f.lines.is_some())));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changes_carry_the_lines_they_add_and_remove() {
        let (dir, git) = temp_repo("numstat");
        std::fs::write(dir.join("edited.md"), "a\nb\nc\n").unwrap();
        std::fs::write(dir.join("gone.md"), "x\ny\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        std::fs::write(dir.join("edited.md"), "a\nB\nc\nd\n").unwrap();
        std::fs::remove_file(dir.join("gone.md")).unwrap();
        std::fs::write(dir.join("new.md"), "1\n2\n3\n").unwrap();
        std::fs::write(dir.join("blob.bin"), b"\0\x01").unwrap();
        let list = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        )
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
        let (dir, git) = temp_repo("since");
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
        let list = changed_files(&dir, &since(start), &Pathspec::All, &AtomicBool::new(false))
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
            base_source(&dir, &start.hash, "edited.md").unwrap(),
            "a\nb\n"
        );
        assert_eq!(base_source(&dir, "HEAD", "edited.md").unwrap(), "a\nB\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listing_never_writes_the_index_or_runs_a_hook() {
        let (dir, git) = temp_repo("hook");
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
        let since = changed_files(
            &dir,
            &since(&commits[1]),
            &Pathspec::All,
            &AtomicBool::new(false),
        )
        .unwrap()
        .unwrap();
        let head = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        )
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
        let (dir, git) = temp_repo("touched-bin");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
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
        let list = changed_files(
            &dir.join("sub"),
            &since(&commits[1]),
            &Pathspec::All,
            &AtomicBool::new(false),
        )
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
        let (dir, git) = temp_repo("gone-commit");
        git(&["init", "-q"]);
        let cancel = AtomicBool::new(false);
        let commits = crate::explorer::commits::recent_commits(&dir, &cancel);
        assert!(matches!(commits, Err(ListError::Git(m)) if m == "no commits yet"));
        let gone = test_commit('1', "gone");
        let listed = changed_files(&dir, &since(&gone), &Pathspec::All, &cancel);
        assert!(
            matches!(listed, Err(ListError::Git(m)) if m.contains("no longer in the repository"))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn git_failing_in_a_repository_says_why_rather_than_no_repository() {
        let (dir, git) = temp_repo("unreadable");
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
        let listed = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        );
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
        let (dir, git) = temp_repo("eqfilter");
        git(&["init", "-q"]);
        git(&["config", "filter.a=b.clean", "cat"]);
        let result = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        );
        assert!(matches!(result, Err(ListError::Git(m)) if m.contains("filter driver")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_filter_driver_named_in_bytes_that_are_not_utf8_stops_the_listing() {
        let (dir, git) = temp_repo("bytefilter");
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        // The driver's name holds 0xff: read as text it would become U+FFFD, another driver.
        std::fs::write(dir.join(".gitattributes"), b"* filter=x\xffy\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        let marker = dir.join("ran");
        let mut config = b"[filter \"x\xffy\"]\n".to_vec();
        config.extend_from_slice(format!("\tclean = touch {}; cat\n", marker.display()).as_bytes());
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(".git/config"))
            .unwrap();
        std::io::Write::write_all(&mut file, &config).unwrap();
        // Same content, a newer timestamp: git would run the clean filter to compare it.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        let result = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        );
        assert!(!marker.exists(), "the repository's filter ran");
        assert!(matches!(result, Err(ListError::Git(m)) if m.contains("UTF-8")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn filter_drivers_past_the_listing_limit_stop_the_listing() {
        let (dir, git) = temp_repo("manyfilters");
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        // More `filter.*` keys than are read, then the driver that runs a program.
        let marker = dir.join("ran");
        let mut config = String::from("[filter \"a\"]\n");
        for i in 0..=FILE_LIMIT {
            config.push_str(&format!("\tk{i} = x\n"));
        }
        config.push_str(&format!(
            "[filter \"evil\"]\n\tclean = touch {}; cat\n",
            marker.display()
        ));
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(".git/config"))
            .unwrap();
        std::io::Write::write_all(&mut file, config.as_bytes()).unwrap();
        std::fs::write(dir.join(".gitattributes"), "* filter=evil\n").unwrap();
        // Same content, a newer timestamp: git would run the clean filter to compare it.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        let result = changed_files(
            &dir,
            &Span::default(),
            &Pathspec::All,
            &AtomicBool::new(false),
        );
        assert!(!marker.exists(), "the repository's filter ran");
        assert!(matches!(result, Err(ListError::Git(m)) if m.contains("filter drivers")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn added_then_deleted_is_no_change_and_rm_cached_is_modified() {
        assert!(parse_status(&entries(&["AD x.md"]), "").is_empty());
        let files = parse_status(&entries(&["D  x.md", "?? x.md"]), "");
        assert_eq!(files[0].kind, ChangeKind::M);
    }
}
