// The recent commits, for the box that picks what `d` / `D` compare the work tree against (`B`).
// Only hashes listed here ever reach git as a revision: nothing typed does.
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::files::{ListError, run_git};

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
        "--format=%H%x1f%cr%x1f%s",
        "-n",
        &limit,
        "HEAD",
        "--",
    ];
    let Some(run) = run_git(root, &args, COMMIT_LIMIT, cancel, &[0])? else {
        return Ok(None);
    };
    Ok(Some(parse_log(&run.entries)))
}

/// `git log -z` entries ("hash␟when␟subject") as commits; one whose hash is not a full hash is
/// left out, so nothing else is ever handed to git as a revision.
fn parse_log(entries: &[String]) -> Vec<Commit> {
    let mut commits = Vec::with_capacity(entries.len());
    for entry in entries {
        let mut fields = entry.splitn(3, '\u{1f}');
        let (Some(hash), Some(when), Some(subject)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // `-z` puts the NUL after each commit; a format's newline may still lead the next one.
        let hash = hash.trim_start_matches('\n');
        if !is_full_hash(hash) {
            continue;
        }
        commits.push(Commit {
            hash: hash.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn log_entries_become_commits_and_only_full_hashes_are_kept() {
        let entries = [
            format!("{HASH}\u{1f}2 hours ago\u{1f}Fix the a/b path\u{1f}split"),
            format!("\n{HASH}\u{1f}now\u{1f}second"),
            "--output=x\u{1f}now\u{1f}not a hash".to_string(),
            "0123abc\u{1f}now\u{1f}too short".to_string(),
            format!("{}\u{1f}now\u{1f}upper case", HASH.to_uppercase()),
            "no fields".to_string(),
        ];
        let commits = parse_log(&entries);
        let got: Vec<(&str, &str, &str)> = commits
            .iter()
            .map(|c| (c.short(), c.when.as_str(), c.subject.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("0123456", "2 hours ago", "Fix the a/b path\u{1f}split"),
                ("0123456", "now", "second"),
            ]
        );
    }

    #[test]
    fn a_browsed_repository_cannot_run_its_gpg_program_through_the_log() {
        let dir = std::env::temp_dir().join(format!("scribe-log-{}", std::process::id()));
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
