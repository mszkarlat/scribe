// Every file under the browsed folder, for the find-a-file box (`o` / `p`). The usual files: in a
// git work tree git lists them, skipping what `.gitignore` ignores (node_modules, build output,
// caches); elsewhere the folders are walked, skipping `.git` and the config's `skip-folders`.
// All files (Tab in the box): the folders walked, skipping only `.git`. Either way at most `limit`
// files. The listings run on a thread; setting the `cancel` flag stops one (git is killed, a walk
// ends).
use std::collections::HashSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::document::read::{Regular, read_regular};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedFrom {
    Git,
    Walk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileList {
    /// Paths relative to the browsed folder, `/`-separated.
    pub paths: Vec<String>,
    /// Every folder a walk met, empty and unreadable ones included, shallowest first. Empty when git
    /// listed the files: it knows no folders, only those its files are in.
    pub folders: Vec<String>,
    pub from: ListedFrom,
    /// The limit was reached: there are more files than listed.
    pub partial: bool,
}

#[derive(Debug)]
pub enum ListError {
    /// The `cancel` flag was set.
    Cancelled,
    Io(io::Error),
    /// git ran and failed: its message.
    Git(String),
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListError::Cancelled => write!(f, "stopped"),
            ListError::Io(e) => write!(f, "{e}"),
            ListError::Git(message) => write!(f, "{message}"),
        }
    }
}

impl From<io::Error> for ListError {
    fn from(e: io::Error) -> ListError {
        ListError::Io(e)
    }
}

/// Most files listed: a bound on memory and time for a huge folder (a home folder, a monorepo).
pub const FILE_LIMIT: usize = 250_000;

/// Never walked: git's own store, not files anyone opens.
const GIT_STORE: &str = ".git";

/// Which files the finder lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileScope {
    /// git's files in a work tree; elsewhere a walk skipping the `skip-folders` names.
    Usual,
    /// Every file, ignored ones and those in skipped folders included: a walk skipping only `.git`.
    All,
}

/// A submodule's entry in git's index: a folder, not a file.
const GITLINK_MODE: &str = "160000";

/// Git variables that point git at another repo or index. Inherited from a shell or a git hook
/// (`GIT_DIR` is set while one runs), they would list some other repo's files as this folder's.
const REPO_VARIABLES: [&str; 5] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
];

fn check(cancel: &AtomicBool) -> Result<(), ListError> {
    if cancel.load(Ordering::SeqCst) {
        Err(ListError::Cancelled)
    } else {
        Ok(())
    }
}

/// The browsed folder's files in `scope`. The usual ones: git's list, or a walk skipping the
/// folders named in `skip` when git lists none (outside a work tree, or a folder git ignores, such
/// as a package under node_modules). A walk shows its progress (see `walk_files`); git's list
/// arrives whole.
pub fn list_files(
    root: &Path,
    scope: FileScope,
    skip: &[String],
    cancel: &AtomicBool,
    limit: usize,
    progress: &mut dyn FnMut(&[String], &[String]),
) -> Result<FileList, ListError> {
    if scope == FileScope::All {
        return walk_files(root, limit, &[], cancel, progress);
    }
    if let Some(from_git) = git_files(root, limit, cancel)?
        && !from_git.paths.is_empty()
    {
        return Ok(from_git);
    }
    walk_files(root, limit, skip, cancel, progress)
}

/// A path git printed, relative to the browsed folder, made only of plain names: a crafted index
/// can list `../../.ssh/config` or `/etc/hosts`, which must never be joined to the root.
pub fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && std::path::Path::new(path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Tracked files still on disk and untracked files that are not ignored, as git lists them; None
/// when `root` is not in a git work tree (or git is not installed). Submodules and nested repos
/// are left out: they are folders.
pub fn git_files(
    root: &Path,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Option<FileList>, ListError> {
    // The three run side by side: the listing takes as long as the slowest (`--others`, which
    // reads every folder), not all three one after another. The first to fail, or to find no work
    // tree, stops the others: their output would be thrown away.
    let stop = AtomicBool::new(false);
    let results = std::thread::scope(|scope| {
        let ls = |args: &'static [&'static str]| {
            let stop = &stop;
            scope.spawn(move || {
                let result = run(root, args, limit, &[cancel, stop], &[0]).map(Ran::output);
                if !matches!(result, Ok(Some(_))) {
                    stop.store(true, Ordering::SeqCst);
                }
                result
            })
        };
        // `--stage` gives each entry's mode: "100644 <hash> 0\tpath".
        let staged = ls(&["ls-files", "-z", "--stage"]);
        let deleted = ls(&["ls-files", "-z", "--deleted"]);
        let others = ls(&["ls-files", "-z", "--others", "--exclude-standard"]);
        [joined(staged), joined(deleted), joined(others)]
    });
    let Some([staged, deleted, others]) = first_outcome(results, cancel)? else {
        return Ok(None);
    };
    let gone: HashSet<&String> = deleted.entries.iter().collect();
    let mut paths = staged_paths(&staged.entries, &gone);
    // A nested repo is listed as its folder, with a trailing slash.
    paths.extend(
        others
            .entries
            .into_iter()
            .filter(|p| !p.ends_with('/') && is_inside(p)),
    );
    let partial = staged.partial || others.partial || paths.len() > limit;
    paths.truncate(limit);
    Ok(Some(FileList {
        folders: Vec::new(),
        paths,
        from: ListedFrom::Git,
        partial,
    }))
}

/// The files of `ls-files --stage` lines ("100644 <hash> 0\tpath"), each once, in git's order:
/// submodules, the paths in `gone` and any not inside the work tree left out.
fn staged_paths(entries: &[String], gone: &HashSet<&String>) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for entry in entries {
        let path = entry
            .split_once('\t')
            .map(|(_, p)| p)
            .unwrap_or(entry)
            .to_string();
        if entry.starts_with(GITLINK_MODE) || gone.contains(&path) || !is_inside(&path) {
            continue;
        }
        // A file in a merge conflict is listed once per stage, one after another.
        if paths.last() == Some(&path) {
            continue;
        }
        paths.push(path);
    }
    paths
}

/// The largest git index (`.git/index`) whose files are listed before the find box asks: about
/// 50,000 tracked files at the 94 to 139 bytes an entry takes in real repos. Past it a launch
/// would scan the whole work tree and hold every path for a box perhaps never opened.
pub const PREFETCH_INDEX_LIMIT: u64 = 6 * 1024 * 1024;

/// The largest `.git` file git reads (`read_gitfile_gently`'s limit): past it git stops with
/// "too large to be a .git file".
const MAX_GIT_FILE: u64 = 1024 * 1024;

/// The size of the git index of the work tree holding `root`, found from `root` upward without
/// running git: `.git` is a folder, or in a linked worktree or submodule a file naming one
/// (`gitdir: <path>`). A repo with nothing staged yet has no index: size 0. As in git, symlinks
/// are followed and a `.git` that is neither a folder nor a regular file (a FIFO, a link to
/// `/dev/zero`) is passed over for the folder above; a `.git` file is read without blocking and
/// only up to git's own limit, so a hostile one can neither hang nor exhaust the prefetch.
pub fn index_size(root: &Path) -> io::Result<u64> {
    let dot_git = root
        .ancestors()
        .map(|folder| folder.join(GIT_STORE))
        .find(|candidate| candidate.is_dir() || candidate.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no .git above the folder"))?;
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = match read_regular(&dot_git, MAX_GIT_FILE)? {
            Regular::Text { source, .. } => source,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a .git that is not a small regular file",
                ));
            }
        };
        let named = gitdir_of(&text).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "a .git file without gitdir")
        })?;
        // A relative gitdir is relative to the folder holding the `.git` file.
        match dot_git.parent() {
            Some(folder) => folder.join(named),
            None => PathBuf::from(named),
        }
    };
    match std::fs::metadata(git_dir.join("index")) {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}

/// The folder a `.git` file names: its `gitdir: <path>` line.
fn gitdir_of(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

/// The three runs' outcome: stopped when the listing was; else, in order, the first run that
/// failed or found no work tree, skipping those it stopped; else their output.
fn first_outcome(
    results: [Result<Option<GitRun>, ListError>; 3],
    cancel: &AtomicBool,
) -> Result<Option<[GitRun; 3]>, ListError> {
    check(cancel)?;
    let mut runs = Vec::new();
    for result in results {
        match result {
            Ok(Some(run)) => runs.push(run),
            Ok(None) => return Ok(None),
            // Stopped because another run failed: that run's outcome is the one to report.
            Err(ListError::Cancelled) => {}
            Err(e) => return Err(e),
        }
    }
    // Only a run that failed stops the others, and its failure returned above.
    <[GitRun; 3]>::try_from(runs)
        .map(Some)
        .map_err(|_| ListError::Cancelled)
}

/// A git run's result from its thread; a thread that panicked is a failed listing.
fn joined(
    handle: std::thread::ScopedJoinHandle<'_, Result<Option<GitRun>, ListError>>,
) -> Result<Option<GitRun>, ListError> {
    match handle.join() {
        Ok(result) => result,
        Err(_) => Err(ListError::Git("git ls-files: its thread panicked".into())),
    }
}

/// What git ignores under `root`: paths relative to it, `/`-separated, a wholly ignored folder as
/// the folder alone (`node_modules`, not its files), and `.` alone when `root` itself is ignored;
/// None when `root` is not in a git work tree.
pub fn ignored_paths(
    root: &Path,
    cancel: &AtomicBool,
) -> Result<Option<HashSet<String>>, ListError> {
    // Asked first: inside an ignored folder ls-files lists only `./`, or below one fails outright.
    // check-ignore exits 0 when the path is ignored, 1 when it is not.
    let Some(own) = run_git(root, &["check-ignore", "-q", "."], 1, cancel, &[0, 1])? else {
        return Ok(None);
    };
    if own.code == 0 {
        return Ok(Some(HashSet::from([".".to_string()])));
    }
    let args = [
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
    ];
    let Some(run) = run_git(root, &args, FILE_LIMIT, cancel, &[0])? else {
        return Ok(None);
    };
    let mut paths = HashSet::new();
    for entry in run.entries {
        let path = entry.strip_suffix('/').unwrap_or(&entry).to_string();
        // `./`: the browsed folder (not itself ignored) holds only ignored files, listed too.
        if path != "." && is_inside(&path) {
            paths.insert(path);
        }
    }
    Ok(Some(paths))
}

/// Where a path stands to what git ignores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ignored {
    No,
    /// One of `ignored_paths` itself (listed greyed), or anything when the browsed folder is.
    Itself,
    /// Below one (build output, dependencies).
    Inside,
}

/// Where `rel` (relative to the browsed folder) stands to `ignored` (from `ignored_paths`).
pub fn ignored_at(rel: &Path, ignored: &HashSet<String>) -> Ignored {
    if ignored.is_empty() {
        return Ignored::No;
    }
    // The browsed folder is itself ignored (`scribe node_modules`): so is everything in it.
    if ignored.contains(".") {
        return Ignored::Itself;
    }
    let parts: Vec<_> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    let mut prefix = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            prefix.push('/');
        }
        prefix.push_str(part);
        if ignored.contains(&prefix) {
            return if i + 1 == parts.len() {
                Ignored::Itself
            } else {
                Ignored::Inside
            };
        }
    }
    Ignored::No
}

/// The most of git's output read: past it the listing counts as cut short.
const MAX_GIT_STDOUT: usize = 64 * 1024 * 1024;
/// The most of git's error output kept (the rest is read and dropped, so git never blocks).
pub(super) const MAX_GIT_STDERR: usize = 64 * 1024;

/// Kill and wait for a child whose output is no longer wanted: never left a zombie.
pub(super) fn reap(child: &mut Child) {
    // Best effort: it may have exited already, and there is nothing to report either way.
    let _ = child.kill();
    let _ = child.wait();
}

/// All of `pipe` read, keeping the first `max` bytes as text.
pub(super) fn read_capped_text(mut pipe: impl Read, max: usize) -> io::Result<String> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let room = max.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    Ok(String::from_utf8_lossy(&kept).into_owned())
}

/// NUL-separated entries from `pipe`, at most `limit` of them and `MAX_GIT_STDOUT` bytes: the
/// entries, what followed the last NUL, and whether the output was cut short.
fn read_entries(mut pipe: impl Read, limit: usize) -> io::Result<(Vec<String>, Vec<u8>, bool)> {
    let mut entries: Vec<String> = Vec::new();
    let mut rest: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 65536];
    let mut total = 0;
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) => return Ok((entries, rest, false)),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        total += n;
        rest.extend_from_slice(&buf[..n]);
        let mut start = 0;
        while let Some(nul) = rest[start..].iter().position(|&b| b == 0) {
            if entries.len() >= limit {
                return Ok((entries, Vec::new(), true));
            }
            entries.push(String::from_utf8_lossy(&rest[start..start + nul]).into_owned());
            start += nul + 1;
        }
        rest.drain(..start);
        if total > MAX_GIT_STDOUT {
            return Ok((entries, Vec::new(), true));
        }
    }
}

/// git in `root`, run the safe way (see `run_git`): its options, environment and pipes set; the
/// caller adds the command.
pub(super) fn safe_git(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        // No hook runs: `git diff` may write the index, which runs `post-index-change`.
        .args([
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .current_dir(root)
        // A partial clone must not fetch missing objects: a fetch runs the repo's
        // `core.sshCommand`, `remote.*.uploadpack` or an `ext::` URL. A git older than 2.45
        // ignores `GIT_NO_LAZY_FETCH`, so no transport is allowed either (local paths and
        // `file://` included); the variable overrides every `protocol.*` key in the repo's config.
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in REPO_VARIABLES {
        command.env_remove(name);
    }
    command
}

/// One `git` run's NUL-separated output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRun {
    pub entries: Vec<String>,
    /// More than `limit` entries: the rest were not read (git was stopped).
    pub partial: bool,
    pub code: i32,
}

/// Run git in `root` the safe way: nothing in the browsed repo's config may run a program
/// (`core.fsmonitor` can), it takes no optional locks, and variables pointing at another repo are
/// removed. At most `limit` entries; None when there is no work tree (exit 128) or no git.
pub fn run_git(
    root: &Path,
    args: &[&str],
    limit: usize,
    cancel: &AtomicBool,
    accept: &[i32],
) -> Result<Option<GitRun>, ListError> {
    run(root, args, limit, &[cancel], accept).map(Ran::output)
}

/// `run_git` in a folder already known to be in a work tree: exit 128 there is git failing (an
/// object a partial clone does not have, a file it cannot read), an error with git's message.
pub fn run_git_in_repo(
    root: &Path,
    args: &[&str],
    limit: usize,
    cancel: &AtomicBool,
    accept: &[i32],
) -> Result<GitRun, ListError> {
    match run(root, args, limit, &[cancel], accept)? {
        Ran::Output(run) => Ok(run),
        Ran::NoRepo(message) => Err(ListError::Git(format!(
            "git {} failed: {message}",
            subcommand(args)
        ))),
    }
}

/// What a git run came to: its output, or no work tree (exit 128, or no git) with git's message.
enum Ran {
    Output(GitRun),
    NoRepo(String),
}

impl Ran {
    /// The output; None for no work tree.
    fn output(self) -> Option<GitRun> {
        match self {
            Ran::Output(run) => Some(run),
            Ran::NoRepo(_) => None,
        }
    }
}

/// The git command `args` run, past the `-c` settings and options before it.
fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if *arg == "-c" {
            i += 2;
            continue;
        }
        if !arg.starts_with('-') {
            return arg;
        }
        i += 1;
    }
    "(no command)"
}

/// `run_git`, telling no work tree apart from the other failures.
fn run(
    root: &Path,
    args: &[&str],
    limit: usize,
    cancels: &[&AtomicBool],
    accept: &[i32],
) -> Result<Ran, ListError> {
    let cancelled = || cancels.iter().any(|c| c.load(Ordering::SeqCst));
    if cancelled() {
        return Err(ListError::Cancelled);
    }
    let mut command = safe_git(root);
    command.args(args);
    let mut child = match command.spawn() {
        Ok(child) => child,
        // No git, or (the same error) no `root`: a walk then reports the folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Ran::NoRepo("git was not found".into()));
        }
        Err(e) => return Err(ListError::Io(e)),
    };
    let (Some(stderr), Some(stdout)) = (child.stderr.take(), child.stdout.take()) else {
        reap(&mut child);
        return Err(ListError::Git("git has no output pipes".into()));
    };
    let errors = std::thread::spawn(move || read_capped_text(stderr, MAX_GIT_STDERR));
    // A git working silently (a large repo, or a config pointing at a FIFO) is stopped as soon as
    // the listing is cancelled, not when it next writes.
    let done = AtomicBool::new(false);
    let pid = child.id() as libc::pid_t;
    let read = std::thread::scope(|scope| {
        let watchdog = scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if cancelled() {
                    // SAFETY: the child is reaped only after this scope ends, so the pid is
                    // still this child's.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                    return;
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
        });
        let read = read_entries(stdout, limit);
        done.store(true, Ordering::SeqCst);
        watchdog.thread().unpark();
        read
    });
    if cancelled() {
        reap(&mut child);
        return Err(ListError::Cancelled);
    }
    let (mut entries, rest, partial) = match read {
        Ok(read) => read,
        Err(e) => {
            reap(&mut child);
            return Err(ListError::Io(e));
        }
    };
    if partial {
        reap(&mut child);
        // stderr ends with the process.
        let _ = errors.join();
        return Ok(Ran::Output(GitRun {
            entries,
            partial: true,
            code: 0,
        }));
    }
    let status = child.wait()?;
    let stderr_text = errors
        .join()
        .map_err(|_| ListError::Git("reading git's errors failed".into()))??;
    // Output that is not NUL-separated (`check-ignore`'s nothing) arrives as one unterminated entry.
    if !rest.is_empty() && entries.len() < limit {
        entries.push(String::from_utf8_lossy(&rest).into_owned());
    }
    let code = status.code();
    // 128: not a git work tree (or one git will not read), unless the caller reads it itself.
    if code == Some(128) && !accept.contains(&128) {
        let message = match stderr_text.trim() {
            "" => "exit 128".to_string(),
            text => text.to_string(),
        };
        return Ok(Ran::NoRepo(message));
    }
    match code {
        Some(code) if accept.contains(&code) => Ok(Ran::Output(GitRun {
            entries,
            partial: false,
            code,
        })),
        _ => {
            let how = match code {
                Some(code) => format!("exit {code}"),
                None => "killed by a signal".to_string(),
            };
            let message = if stderr_text.trim().is_empty() {
                how
            } else {
                stderr_text.trim().to_string()
            };
            Err(ListError::Git(format!(
                "git {} failed: {message}",
                subcommand(args)
            )))
        }
    }
}

/// Breadth first, so a limit reached leaves out the deepest files rather than whole top folders.
/// Folders named `.git` or in `skip` are not entered, at any depth. One depth at a time, its
/// folders read on several threads (reading a folder is mostly waiting on the disk) and their
/// files taken in folder order: the same list, in the same order, as reading them one by one.
/// The folders met are listed too, whatever they hold and whether or not they can be read.
/// After each depth `progress` gets the files and the folders listed so far: the shallowest, which
/// the finder ranks first, so a box can show them while deeper folders are read.
pub fn walk_files(
    root: &Path,
    limit: usize,
    skip: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&[String], &[String]),
) -> Result<FileList, ListError> {
    let mut paths: Vec<String> = Vec::new();
    let mut all_folders: Vec<String> = Vec::new();
    let mut level: Vec<String> = vec![String::new()];
    while !level.is_empty() {
        check(cancel)?;
        let room = limit - paths.len();
        let reader = |rel: &str| read_folder(root, rel, skip);
        let folders = read_level(&level, room, cancel, &reader, |f: &Folder| f.files.len())?;
        let mut next: Vec<String> = Vec::new();
        // Folders past the last one read hold no file the limit leaves room for.
        for folder in folders.into_iter().flatten() {
            all_folders.extend(folder.dirs.iter().cloned());
            for file in folder.files {
                if paths.len() >= limit {
                    return Ok(FileList {
                        folders: all_folders,
                        paths,
                        from: ListedFrom::Walk,
                        partial: true,
                    });
                }
                paths.push(file);
            }
            next.extend(folder.dirs);
        }
        level = next;
        if !level.is_empty() {
            progress(&paths, &all_folders);
        }
    }
    Ok(FileList {
        folders: all_folders,
        paths,
        from: ListedFrom::Walk,
        partial: false,
    })
}

/// Most threads reading one depth's folders: past this many the disk, not the threads, sets
/// the pace.
const WALK_THREADS: usize = 8;

/// One folder's entries, as relative paths in name order.
struct Folder {
    files: Vec<String>,
    /// The folders below it to walk next.
    dirs: Vec<String>,
}

/// The folders of one depth, each read once by `read`, in `level`'s order; None for one with
/// nothing to list (unreadable, gone) or left unread. Reading stops past the folder whose `size`
/// (counting those before it) outnumbers `room`: nothing after it is listed, and one more marks
/// the list partial.
fn read_level<T: Send>(
    level: &[String],
    room: usize,
    cancel: &AtomicBool,
    read: &(dyn Fn(&str) -> Result<Option<T>, ListError> + Sync),
    size: fn(&T) -> usize,
) -> Result<Vec<Option<T>>, ListError> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(WALK_THREADS)
        .min(level.len());
    if threads <= 1 {
        let mut folders = Vec::new();
        let mut found = 0;
        for rel in level {
            check(cancel)?;
            let folder = read(rel)?;
            found += folder.as_ref().map_or(0, size);
            folders.push(folder);
            if found > room {
                break;
            }
        }
        return Ok(folders);
    }
    // Each thread takes the next folder in order, so those read are always the first ones. The
    // first to fail stops the rest: the walk fails, so what they read would be thrown away.
    let taken = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let read_some = || -> Result<Vec<(usize, Option<T>)>, ListError> {
        let mut done = Vec::new();
        loop {
            check(cancel)?;
            if failed.load(Ordering::SeqCst) || found.load(Ordering::SeqCst) > room {
                return Ok(done);
            }
            let i = taken.fetch_add(1, Ordering::SeqCst);
            let Some(rel) = level.get(i) else {
                return Ok(done);
            };
            let folder = match read(rel) {
                Ok(folder) => folder,
                Err(e) => {
                    failed.store(true, Ordering::SeqCst);
                    return Err(e);
                }
            };
            found.fetch_add(folder.as_ref().map_or(0, size), Ordering::SeqCst);
            done.push((i, folder));
        }
    };
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(read_some)).collect();
        workers
            .into_iter()
            .map(|worker| match worker.join() {
                Ok(result) => result,
                Err(_) => Err(ListError::Io(io::Error::other("a walking thread panicked"))),
            })
            .collect::<Vec<_>>()
    });
    let mut folders: Vec<Option<T>> = (0..level.len()).map(|_| None).collect();
    for result in results {
        for (i, folder) in result? {
            folders[i] = folder;
        }
    }
    Ok(folders)
}

/// The entries of `rel` under `root`, in name order; None when it cannot be listed but its parent
/// could (the explorer shows why when it is opened). `root` itself unreadable is an error.
fn read_dir_sorted(root: &Path, rel: &str) -> Result<Option<Vec<std::fs::DirEntry>>, ListError> {
    let entries = match std::fs::read_dir(root.join(rel)) {
        Ok(read) => read.collect::<io::Result<Vec<_>>>(),
        Err(e) => Err(e),
    };
    let mut entries = match entries {
        Ok(entries) => entries,
        // The browsed folder itself unreadable or gone is a fault, reported in the box.
        Err(e) if rel.is_empty() => return Err(ListError::Io(e)),
        // This process is out of files or memory: every folder would fail, so the list would lie.
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EMFILE | libc::ENFILE | libc::ENOMEM)
            ) =>
        {
            return Err(ListError::Io(e));
        }
        // Any other error is that folder's own: unreadable, gone since its parent was read, or odd
        // (on Linux an exited process's `/proc/<pid>/net` is EINVAL). One must not cost the rest.
        Err(_) => return Ok(None),
    };
    entries.sort_by_key(|e| e.file_name());
    Ok(Some(entries))
}

/// `rel` joined under its parent's relative path.
fn child_path(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

/// The files and folders to walk in `rel`; None when it cannot be listed (see `read_dir_sorted`).
fn read_folder(root: &Path, rel: &str, skip: &[String]) -> Result<Option<Folder>, ListError> {
    let Some(entries) = read_dir_sorted(root, rel)? else {
        return Ok(None);
    };
    let mut folder = Folder {
        files: Vec::new(),
        dirs: Vec::new(),
    };
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = child_path(rel, &name);
        // Gone since the folder was read, where the filesystem needs a second look for the kind.
        let Ok(kind) = e.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if name != GIT_STORE && !skip.contains(&name) {
                folder.dirs.push(path);
            }
            continue;
        }
        // Regular files only: a symlink may point at a folder (and is not followed: it could
        // loop), and a pipe or socket has nothing to read.
        if kind.is_file() {
            folder.files.push(path);
        }
    }
    Ok(Some(folder))
}

// ---- projects ----

/// Most folders the project walk reads: a bound on time for a home folder full of things that are
/// not code (photo libraries, unpacked archives). Projects are never entered, so this is spent on
/// the folders between the roots and the projects.
pub const FOLDER_LIMIT: usize = 250_000;

/// One folder as the project walk sees it: a project (it holds `.git`), or the folders to walk
/// next.
enum Place {
    Project,
    Folders(Vec<String>),
}

/// The git projects under `roots`, as absolute paths, each once: every folder holding `.git` (a
/// folder, or a file for a worktree or submodule), found breadth first with no depth limit. A
/// project is not entered (nested repos are not listed), nor a hidden folder or one named in
/// `skip`, and symlinks are not followed. At most `limit` folders are read, in all; past it the
/// list is partial, the deepest folders left unread. After each depth `progress` gets the projects
/// found so far.
pub fn walk_repos(
    roots: &[PathBuf],
    limit: usize,
    skip: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&[String]),
) -> Result<FileList, ListError> {
    let mut found: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut read = 0;
    for root in roots {
        let mut level: Vec<String> = vec![String::new()];
        while !level.is_empty() {
            check(cancel)?;
            let room = limit.saturating_sub(read);
            let reader = |rel: &str| read_place(root, rel, skip);
            let places = read_level(&level, room, cancel, &reader, |_| 1)?;
            let mut next: Vec<String> = Vec::new();
            for (rel, place) in level.iter().zip(places) {
                if read >= limit {
                    return Ok(FileList {
                        folders: Vec::new(),
                        paths: found,
                        from: ListedFrom::Walk,
                        partial: true,
                    });
                }
                read += 1;
                match place {
                    Some(Place::Project) => {
                        // `join("")` would add a trailing `/` to a root that is a project.
                        let at = if rel.is_empty() {
                            root.clone()
                        } else {
                            root.join(rel)
                        };
                        let path = at.to_string_lossy().into_owned();
                        if seen.insert(path.clone()) {
                            found.push(path);
                        }
                    }
                    Some(Place::Folders(dirs)) => next.extend(dirs),
                    None => {}
                }
            }
            level = next;
            progress(&found);
        }
    }
    Ok(FileList {
        folders: Vec::new(),
        paths: found,
        from: ListedFrom::Walk,
        partial: false,
    })
}

/// `rel` as the project walk sees it; None when it cannot be listed (see `read_dir_sorted`).
fn read_place(root: &Path, rel: &str, skip: &[String]) -> Result<Option<Place>, ListError> {
    let Some(entries) = read_dir_sorted(root, rel)? else {
        return Ok(None);
    };
    let mut dirs = Vec::new();
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == GIT_STORE {
            return Ok(Some(Place::Project));
        }
        let hidden = name.starts_with('.');
        if hidden || skip.contains(&name) {
            continue;
        }
        // `file_type` does not follow a symlink: a link to a folder is not a folder here.
        if e.file_type().is_ok_and(|kind| kind.is_dir()) {
            dirs.push(child_path(rel, &name));
        }
    }
    Ok(Some(Place::Folders(dirs)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(path: &str) -> Result<Option<GitRun>, ListError> {
        Ok(Some(GitRun {
            entries: vec![path.to_string()],
            partial: false,
            code: 0,
        }))
    }

    fn outcome(results: [Result<Option<GitRun>, ListError>; 3]) -> String {
        match first_outcome(results, &AtomicBool::new(false)) {
            Ok(Some(runs)) => runs.map(|r| r.entries.join(",")).join(" "),
            Ok(None) => "no work tree".to_string(),
            Err(e) => format!("error: {e}"),
        }
    }

    /// A fresh folder for test `tag` holding `dirs` (a name ending in `/.git` makes a project,
    /// `.git` as a file when it is `.git=file`).
    fn tree(tag: &str, dirs: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("scribe-walk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in dirs {
            match dir.strip_suffix("=file") {
                Some(file) => {
                    let path = root.join(file);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, "gitdir: elsewhere\n").unwrap();
                }
                None => std::fs::create_dir_all(root.join(dir)).unwrap(),
            }
        }
        root
    }

    fn projects(roots: &[PathBuf], limit: usize, skip: &[&str]) -> (Vec<String>, bool) {
        let skip: Vec<String> = skip.iter().map(|s| s.to_string()).collect();
        let list = walk_repos(roots, limit, &skip, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let base = roots[0].to_string_lossy().into_owned();
        let paths = list
            .paths
            .iter()
            .map(|p| p.strip_prefix(&base).unwrap_or(p).to_string())
            .collect();
        (paths, list.partial)
    }

    #[test]
    fn a_partial_clone_fetches_nothing_from_a_git_that_ignores_no_lazy_fetch() {
        let (dir, git) = crate::explorer::test_repo::temp_repo("lazyfetch");
        std::fs::write(dir.join("a.md"), "one\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        let blob = Command::new("git")
            .args(["rev-parse", "HEAD:a.md"])
            .current_dir(&dir)
            .output()
            .unwrap()
            .stdout;
        let blob = String::from_utf8(blob).unwrap();
        let blob = blob.trim();
        std::fs::remove_file(dir.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
        // A promisor remote at a local path whose upload-pack command is the payload, with every
        // protocol allowed by the repo's own config.
        let marker = dir.join("ran");
        let remote = dir.join("remote");
        std::fs::create_dir(&remote).unwrap();
        git(&["-C", "remote", "init", "-q", "--bare"]);
        git(&["config", "core.repositoryformatversion", "1"]);
        let config = format!(
            "[extensions]\n\tpartialClone = origin\n[remote \"origin\"]\n\turl = {}\n\
             \tpromisor = true\n\tuploadpack = touch {}; git-upload-pack\n[protocol]\n\
             \tallow = always\n",
            remote.display(),
            marker.display()
        );
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(".git/config"))
            .unwrap();
        std::io::Write::write_all(&mut file, config.as_bytes()).unwrap();
        // As a git older than `GIT_NO_LAZY_FETCH` runs it.
        let output = safe_git(&dir)
            .env_remove("GIT_NO_LAZY_FETCH")
            .args(["cat-file", "blob", blob])
            .output()
            .unwrap();
        assert!(!marker.exists(), "the repository's upload-pack ran");
        assert!(!output.status.success());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_project_walk_finds_projects_at_any_depth_and_never_enters_one() {
        let root = tree(
            "deep",
            &[
                "a/.git",
                "a/nested/.git",
                "b/c/d/e/f/g/h/deep/.git",
                "w/worktree/.git=file",
                ".hidden/plugin/.git",
                "node_modules/pkg/.git",
                "plain/folder",
            ],
        );
        let (paths, partial) = projects(std::slice::from_ref(&root), 1000, &["node_modules"]);
        assert_eq!(paths, ["/a", "/w/worktree", "/b/c/d/e/f/g/h/deep"]);
        assert!(!partial);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_project_walk_lists_a_root_that_is_a_project_and_each_project_once() {
        let root = tree("roots", &[".git", "sub/.git"]);
        let (paths, _) = projects(&[root.clone(), root.clone()], 1000, &[]);
        assert_eq!(paths, [""]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_project_walk_does_not_follow_symlinks() {
        let root = tree("links", &["real/p/.git"]);
        std::os::unix::fs::symlink(&root, root.join("real/loop")).unwrap();
        std::os::unix::fs::symlink(root.join("real/p"), root.join("link")).unwrap();
        let (paths, _) = projects(std::slice::from_ref(&root), 1000, &[]);
        assert_eq!(paths, ["/real/p"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_project_walk_stops_at_the_folder_limit_leaving_the_deepest_out() {
        let root = tree("cap", &["a/.git", "b/.git", "c/d/.git"]);
        // The root, a, b, c: d is one folder too many.
        let (paths, partial) = projects(std::slice::from_ref(&root), 4, &[]);
        assert_eq!(paths, ["/a", "/b"]);
        assert!(partial);
        let (all, partial) = projects(std::slice::from_ref(&root), 5, &[]);
        assert_eq!(all, ["/a", "/b", "/c/d"]);
        assert!(!partial);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_project_walk_reports_progress_after_each_depth() {
        let root = tree("progress", &["a/.git", "b/c/.git"]);
        let mut seen: Vec<usize> = Vec::new();
        let roots = [root.clone()];
        walk_repos(&roots, 100, &[], &AtomicBool::new(false), &mut |found| {
            seen.push(found.len())
        })
        .unwrap();
        assert_eq!(seen, [0, 1, 2]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_git_runs_report_the_first_real_outcome_not_the_runs_it_stopped() {
        let failed = || Err(ListError::Git("index corrupt".into()));
        let stopped = || Err(ListError::Cancelled);
        assert_eq!(outcome([ran("a"), ran("b"), ran("c")]), "a b c");
        assert_eq!(
            outcome([stopped(), failed(), stopped()]),
            "error: index corrupt"
        );
        assert_eq!(outcome([stopped(), Ok(None), stopped()]), "no work tree");
        assert_eq!(
            outcome([failed(), Ok(None), ran("c")]),
            "error: index corrupt"
        );
        // The listing itself stopped: that, whatever the runs say.
        let cancelled = first_outcome([failed(), ran("b"), ran("c")], &AtomicBool::new(true));
        assert!(matches!(cancelled, Err(ListError::Cancelled)));
    }
}
