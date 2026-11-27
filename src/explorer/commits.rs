// The recent commits, for the box that picks what `c` / `d` compare (`b`), and what a pick
// compares: one commit's own changes, a run of them, or everything from one to the work tree.
// Only hashes listed here (and the empty tree's) ever reach git as a revision: nothing typed does.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::files::{ListError, run_git, run_git_in_repo};

/// Most commits offered: an agent's session, with room to spare.
pub const COMMIT_LIMIT: usize = 200;

/// Cells of a hash shown, as git abbreviates it.
const SHORT_HASH: usize = 7;
/// A subject is cut to this many characters: it is folded, searched and drawn on every paint.
const SUBJECT_MAX_CHARS: usize = 300;

/// One commit, newest first in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// The full hash: 40 (SHA-1) or 64 (SHA-256) lowercase hex digits.
    pub hash: String,
    /// Its first parent's full hash; None for a first commit.
    pub parent: Option<String>,
    /// When it was committed, as git says it ("3 hours ago").
    pub when: String,
    /// Its subject line, raw: sanitised where it is drawn.
    pub subject: String,
}

impl Commit {
    pub fn short(&self) -> &str {
        &self.hash[..SHORT_HASH]
    }
}

/// The newest commits on HEAD, at most `COMMIT_LIMIT`; None when `root` is not in a git work
/// tree, an error before the first commit. Signatures are not checked (`log.showSignature` would
/// run the repository's `gpg.program`), and no notes, decorations or mailmap (whose file may be a
/// FIFO that never ends) are read.
pub fn recent_commits(root: &Path, cancel: &AtomicBool) -> Result<Option<Vec<Commit>>, ListError> {
    // `git log HEAD` exits 128 on an unborn HEAD, which reads as no repository.
    let Some(head) = run_git(
        root,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        1,
        cancel,
        &[0, 1],
    )?
    else {
        return Ok(None);
    };
    if head.code != 0 {
        return Err(ListError::Git("no commits yet".into()));
    }
    let limit = COMMIT_LIMIT.to_string();
    let args = [
        "-c",
        "log.showSignature=false",
        "log",
        "--no-show-signature",
        "--no-mailmap",
        "--no-decorate",
        "--no-notes",
        "--no-color",
        "-z",
        "--format=%H%x1f%P%x1f%cr%x1f%s",
        "-n",
        &limit,
        "HEAD",
        "--",
    ];
    let run = run_git_in_repo(root, &args, COMMIT_LIMIT, cancel, &[0])?;
    Ok(Some(parse_log(&run.entries)))
}

/// `git log -z` entries ("hash␟parents␟when␟subject") as commits; one whose hash or first parent
/// is not a full hash is left out, so nothing else is ever handed to git as a revision.
fn parse_log(entries: &[String]) -> Vec<Commit> {
    let mut commits = Vec::with_capacity(entries.len());
    for entry in entries {
        let mut fields = entry.splitn(4, '\u{1f}');
        let (Some(hash), Some(parents), Some(when), Some(subject)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // `-z` puts the NUL after each commit; a format's newline may still lead the next one.
        let hash = hash.trim_start_matches('\n');
        if !is_full_hash(hash) {
            continue;
        }
        // A merge has several, space-separated: its changes are those against the first.
        let parent = parents.split(' ').next().filter(|p| !p.is_empty());
        if parent.is_some_and(|p| !is_full_hash(p)) {
            continue;
        }
        commits.push(Commit {
            hash: hash.to_string(),
            parent: parent.map(str::to_string),
            when: when.to_string(),
            subject: subject
                .trim_end_matches('\n')
                .chars()
                .take(SUBJECT_MAX_CHARS)
                .collect(),
        });
    }
    commits
}

fn is_full_hash(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The tree with nothing in it, which git knows without storing it: what a first commit's
/// changes are against. Its hash differs with the repository's hash (SHA-1, SHA-256).
const EMPTY_TREE_SHA1: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EMPTY_TREE_SHA256: &str = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";

/// Whether `rev` is the empty tree: a tree, not a commit.
pub fn is_empty_tree(rev: &str) -> bool {
    rev == EMPTY_TREE_SHA1 || rev == EMPTY_TREE_SHA256
}

/// The empty tree in the hash a repository whose commits look like `hash` uses.
fn empty_tree_like(hash: &str) -> &'static str {
    if hash.len() == 64 {
        EMPTY_TREE_SHA256
    } else {
        EMPTY_TREE_SHA1
    }
}

/// What `c` / `d` compare: an older side and a newer one. The default is HEAD against the work
/// tree, as `c` / `d` start.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Span {
    /// The older side: a full hash (a listed commit's first parent, or the empty tree before a
    /// first commit); None: HEAD.
    pub base: Option<String>,
    /// The newer side: a listed commit's full hash; None: the work tree.
    pub tip: Option<String>,
    /// What the banner and status bar call it ("a1b2c3d", "a1b2c3d to e4f5a6b", "a1b2c3d to
    /// work tree"); None for HEAD against the work tree.
    pub label: Option<String>,
}

impl Span {
    /// The older side as git takes it.
    pub fn base_rev(&self) -> &str {
        self.base.as_deref().unwrap_or("HEAD")
    }
}

/// One row of the commit box: the work tree (its uncommitted changes) on top, then the commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitRow {
    WorkTree,
    Commit(Commit),
}

/// Everything from `older` to `newer`, both included: two rows of the commit box, `newer` above
/// (or the same row, for one commit's own changes, or the work tree's).
pub fn span_of(newer: &CommitRow, older: &CommitRow) -> Span {
    let CommitRow::Commit(old) = older else {
        return Span::default();
    };
    let base = match &old.parent {
        Some(parent) => parent.clone(),
        None => empty_tree_like(&old.hash).to_string(),
    };
    let (tip, label) = match newer {
        CommitRow::WorkTree => (None, format!("{} to work tree", old.short())),
        CommitRow::Commit(new) if new.hash == old.hash => {
            (Some(new.hash.clone()), old.short().to_string())
        }
        CommitRow::Commit(new) => (
            Some(new.hash.clone()),
            format!("{} to {}", old.short(), new.short()),
        ),
    };
    Span {
        base: Some(base),
        tip,
        label: Some(label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::test_repo::temp_repo;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    const PARENT: &str = "fedcba9876543210fedcba9876543210fedcba98";

    #[test]
    fn log_entries_become_commits_and_only_full_hashes_are_kept() {
        let entries = [
            format!("{HASH}\u{1f}{PARENT}\u{1f}2 hours ago\u{1f}Fix the a/b path\u{1f}split"),
            format!("\n{HASH}\u{1f}\u{1f}now\u{1f}first"),
            format!("{HASH}\u{1f}{PARENT} {HASH}\u{1f}now\u{1f}merge"),
            format!("--output=x\u{1f}{PARENT}\u{1f}now\u{1f}not a hash"),
            format!("{HASH}\u{1f}HEAD~1\u{1f}now\u{1f}parent not a hash"),
            format!("0123abc\u{1f}{PARENT}\u{1f}now\u{1f}too short"),
            format!("{}\u{1f}\u{1f}now\u{1f}upper case", HASH.to_uppercase()),
            "no fields".to_string(),
        ];
        let commits = parse_log(&entries);
        let got: Vec<(&str, Option<&str>, &str, &str)> = commits
            .iter()
            .map(|c| {
                (
                    c.short(),
                    c.parent.as_deref(),
                    c.when.as_str(),
                    c.subject.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (
                    "0123456",
                    Some(PARENT),
                    "2 hours ago",
                    "Fix the a/b path\u{1f}split"
                ),
                ("0123456", None, "now", "first"),
                ("0123456", Some(PARENT), "now", "merge"),
            ]
        );
    }

    fn commit(hash: &str, parent: Option<&str>) -> CommitRow {
        CommitRow::Commit(Commit {
            hash: hash.into(),
            parent: parent.map(String::from),
            when: "now".into(),
            subject: "s".into(),
        })
    }

    #[test]
    fn a_span_runs_from_the_older_rows_parent_to_the_newer_row() {
        let newer = commit(HASH, Some(PARENT));
        let older = commit(PARENT, None);
        let tree = &CommitRow::WorkTree;
        assert_eq!(span_of(tree, tree), Span::default());
        assert_eq!(Span::default().base_rev(), "HEAD");
        let one = span_of(&newer, &newer);
        assert_eq!(
            (one.base_rev(), one.tip.as_deref(), one.label.as_deref()),
            (PARENT, Some(HASH), Some("0123456"))
        );
        // A first commit's changes are against the empty tree.
        let run = span_of(&newer, &older);
        assert!(is_empty_tree(run.base_rev()));
        assert_eq!(
            (run.tip.as_deref(), run.label.as_deref()),
            (Some(HASH), Some("fedcba9 to 0123456"))
        );
        let to_disk = span_of(tree, &newer);
        assert_eq!(
            (
                to_disk.base_rev(),
                to_disk.tip.as_deref(),
                to_disk.label.as_deref()
            ),
            (PARENT, None, Some("0123456 to work tree"))
        );
        let sha256 = "ab".repeat(32);
        assert_eq!(
            span_of(&commit(&sha256, None), &commit(&sha256, None)).base_rev(),
            EMPTY_TREE_SHA256
        );
    }

    #[test]
    fn git_failing_in_a_repository_says_why_rather_than_no_repository() {
        let (dir, git) = temp_repo("log-broken");
        std::fs::write(dir.join("a.md"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-qm", "one"]);
        std::fs::write(dir.join("a.md"), "b\n").unwrap();
        git(&["commit", "-qam", "two"]);
        // HEAD reads, its parent is gone: `git log` exits 128 in a repository.
        let commits = recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        let parent = &commits[1].hash;
        let object = dir
            .join(".git/objects")
            .join(&parent[..2])
            .join(&parent[2..]);
        std::fs::remove_file(object).unwrap();
        let listed = recent_commits(&dir, &AtomicBool::new(false));
        let Err(ListError::Git(message)) = listed else {
            panic!("listed: {listed:?}");
        };
        assert!(message.starts_with("git log failed: "), "{message}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_browsed_repository_cannot_run_its_gpg_program_through_the_log() {
        let (dir, git) = temp_repo("log");
        // Executable scripts: a fake signer, and the program a check of a signature would run.
        let script = |name: &str, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.display().to_string()
        };
        let signer = script(
            "signer.sh",
            "cat >/dev/null\n\
             echo '[GNUPG:] SIG_CREATED D 1 8 00 0 X' >&2\n\
             printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nx\\n-----END PGP SIGNATURE-----\\n'\n",
        );
        let marker = dir.join("ran");
        let checker = script("gpg.sh", &format!("touch {}\n", marker.display()));
        std::fs::write(dir.join("f.txt"), "a\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "f.txt"]);
        git(&["commit", "-qm", "first"]);
        std::fs::write(dir.join("f.txt"), "b\n").unwrap();
        // Signed, so showing its signature would run the checker.
        git(&[
            "-c",
            &format!("gpg.program={signer}"),
            "commit",
            "-qam",
            "second",
            "-S",
        ]);
        git(&["config", "log.showSignature", "true"]);
        git(&["config", "gpg.program", &checker]);
        let commits = recent_commits(&dir, &AtomicBool::new(false))
            .unwrap()
            .unwrap();
        assert!(!marker.exists(), "the repository's gpg.program ran");
        let subjects: Vec<&str> = commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["second", "first"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
