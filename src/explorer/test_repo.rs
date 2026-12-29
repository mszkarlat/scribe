// Test helpers for the explorer's git listings: a throwaway repository and commits to list.
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use super::commits::Commit;

/// A fresh, empty folder for test `tag` (not yet a repository), and a `git` that runs in it with
/// a fixed author and no signing, failing the test when git does.
pub fn temp_repo(tag: &str) -> (PathBuf, impl Fn(&[&str])) {
    let root = std::env::temp_dir().join(format!("scribe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let dir = root.clone();
    let git = move |args: &[&str]| {
        let ok = std::process::Command::new("git")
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
    (root, git)
}

/// A commit as `git log` lists it, its hash `hex` 40 times.
pub fn test_commit(hex: char, subject: &str) -> Commit {
    Commit {
        hash: hex.to_string().repeat(40),
        parent: None,
        when: "now".into(),
        subject: subject.into(),
    }
}

/// A FIFO at `path`: git blocks for ever opening it to read, until something opens it to write.
pub fn make_fifo(path: &Path) {
    let node = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    // SAFETY: a valid path; mkfifo only creates the node.
    assert_eq!(unsafe { libc::mkfifo(node.as_ptr(), 0o600) }, 0);
}

/// Whether anything holds the FIFO at `path` open to read (a git blocked on it), which opening it
/// to write releases: opened without blocking, it fails when nothing reads.
pub fn release_fifo(path: &Path) -> bool {
    OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .is_ok()
}
