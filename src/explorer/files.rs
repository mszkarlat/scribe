// Every file under the browsed folder, for the find-a-file box (`o` / `p`). In a git work tree git
// lists them, skipping what `.gitignore` ignores (node_modules, build output, caches); elsewhere
// the folders are walked, skipping `.git` and `node_modules`. Either way at most `limit` files.
// The listings run on a thread; setting the `cancel` flag stops one (git is killed, a walk ends).
use std::collections::{HashSet, VecDeque};
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListedFrom {
    Git,
    Walk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileList {
    /// Paths relative to the browsed folder, `/`-separated.
    pub paths: Vec<String>,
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
pub const FILE_LIMIT: usize = 50_000;

/// Folders never walked outside a git repo: too large to be worth a search.
const SKIPPED: [&str; 2] = [".git", "node_modules"];

/// A submodule's entry in git's index: a folder, not a file.
const GITLINK_MODE: &str = "160000";

/// Git variables that point git at another repo or index. Inherited from a shell or a git hook
/// (`GIT_DIR` is set while one runs), they would list some other repo's files as this folder's.
pub(super) const REPO_VARIABLES: [&str; 5] = [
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

/// The browsed folder's files: git's list, or a walk when git lists none (outside a work tree,
/// or a folder git ignores, such as a package under node_modules).
pub fn list_files(root: &Path, cancel: &AtomicBool, limit: usize) -> Result<FileList, ListError> {
    if let Some(from_git) = git_files(root, limit, cancel)?
        && !from_git.paths.is_empty()
    {
        return Ok(from_git);
    }
    walk_files(root, limit, cancel)
}

/// Tracked files still on disk and untracked files that are not ignored, as git lists them; None
/// when `root` is not in a git work tree (or git is not installed). Submodules and nested repos
/// are left out: they are folders.
pub fn git_files(
    root: &Path,
    limit: usize,
    cancel: &AtomicBool,
) -> Result<Option<FileList>, ListError> {
    // `--stage` gives each entry's mode: "100644 <hash> 0\tpath".
    let Some(staged) = run_git(root, &["ls-files", "-z", "--stage"], limit, cancel, &[0])? else {
        return Ok(None);
    };
    let Some(deleted) = run_git(root, &["ls-files", "-z", "--deleted"], limit, cancel, &[0])?
    else {
        return Ok(None);
    };
    let Some(others) = run_git(
        root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
        limit,
        cancel,
        &[0],
    )?
    else {
        return Ok(None);
    };
    let gone: HashSet<&String> = deleted.entries.iter().collect();
    let mut paths: Vec<String> = Vec::new();
    for entry in &staged.entries {
        let path = entry
            .split_once('\t')
            .map(|(_, p)| p)
            .unwrap_or(entry)
            .to_string();
        if entry.starts_with(GITLINK_MODE) || gone.contains(&path) {
            continue;
        }
        // A file in a merge conflict is listed once per stage, one after another.
        if paths.last() == Some(&path) {
            continue;
        }
        paths.push(path);
    }
    // A nested repo is listed as its folder, with a trailing slash.
    paths.extend(others.entries.into_iter().filter(|p| !p.ends_with('/')));
    let partial = staged.partial || others.partial || paths.len() > limit;
    paths.truncate(limit);
    Ok(Some(FileList {
        paths,
        from: ListedFrom::Git,
        partial,
    }))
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
        if path != "." {
            paths.insert(path);
        }
    }
    Ok(Some(paths))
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
    check(cancel)?;
    let mut command = Command::new("git");
    command
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(root);
    // A partial clone must not fetch missing objects from the network.
    command.env("GIT_NO_LAZY_FETCH", "1");
    for name in REPO_VARIABLES {
        command.env_remove(name);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        // No git, or (the same error) no `root`: a walk then reports the folder.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ListError::Io(e)),
    };
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| ListError::Git("git has no stderr".into()))?;
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        stderr.read_to_string(&mut text).map(|_| text)
    });
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| ListError::Git("git has no stdout".into()))?;
    let mut entries: Vec<String> = Vec::new();
    let mut rest: Vec<u8> = Vec::new();
    let mut buf = vec![0u8; 65536];
    let mut partial = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            child.kill()?;
            child.wait()?;
            return Err(ListError::Cancelled);
        }
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            break;
        }
        rest.extend_from_slice(&buf[..n]);
        while let Some(nul) = rest.iter().position(|&b| b == 0) {
            if entries.len() >= limit {
                partial = true;
                break;
            }
            entries.push(String::from_utf8_lossy(&rest[..nul]).into_owned());
            rest.drain(..=nul);
        }
        if partial {
            child.kill()?;
            break;
        }
    }
    let status = child.wait()?;
    let stderr_text = errors
        .join()
        .map_err(|_| ListError::Git("reading git's errors failed".into()))??;
    if partial {
        return Ok(Some(GitRun {
            entries,
            partial: true,
            code: 0,
        }));
    }
    // Output that is not NUL-separated (`check-ignore`'s nothing) arrives as one unterminated entry.
    if !rest.is_empty() && entries.len() < limit {
        entries.push(String::from_utf8_lossy(&rest).into_owned());
    }
    let code = status.code();
    // 128: not a git work tree (or one git will not read).
    if code == Some(128) {
        return Ok(None);
    }
    match code {
        Some(code) if accept.contains(&code) => Ok(Some(GitRun {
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
            Err(ListError::Git(format!("git {} failed: {message}", args[0])))
        }
    }
}

/// Breadth first, so a limit reached leaves out the deepest files rather than whole top folders.
pub fn walk_files(root: &Path, limit: usize, cancel: &AtomicBool) -> Result<FileList, ListError> {
    let mut paths: Vec<String> = Vec::new();
    let mut queue: VecDeque<String> = VecDeque::from([String::new()]);
    while let Some(rel) = queue.pop_front() {
        check(cancel)?;
        let entries = match std::fs::read_dir(root.join(&rel)) {
            Ok(read) => read.collect::<io::Result<Vec<_>>>(),
            Err(e) => Err(e),
        };
        let mut entries = match entries {
            Ok(entries) => entries,
            // The browsed folder itself unreadable or gone is a fault, reported in the box.
            Err(e) if rel.is_empty() => return Err(ListError::Io(e)),
            // A folder below it unreadable, or gone since its parent was read, has no files to
            // find (the explorer shows why when it is opened).
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(e) => return Err(ListError::Io(e)),
        };
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let kind = e.file_type()?;
            if kind.is_dir() {
                if !SKIPPED.contains(&name.as_str()) {
                    queue.push_back(path);
                }
                continue;
            }
            // Regular files only: a symlink may point at a folder (and is not followed: it could
            // loop), and a pipe or socket has nothing to read.
            if !kind.is_file() {
                continue;
            }
            if paths.len() >= limit {
                return Ok(FileList {
                    paths,
                    from: ListedFrom::Walk,
                    partial: true,
                });
            }
            paths.push(path);
        }
    }
    Ok(FileList {
        paths,
        from: ListedFrom::Walk,
        partial: false,
    })
}
