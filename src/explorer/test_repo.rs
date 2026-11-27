// Test helpers for the explorer's git listings: a throwaway repository and commits to list.
use std::path::PathBuf;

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
