// New versions. `scribe update` installs the latest release over a copy the shell installer made. The
// "new version available" notice: at most once a day the viewer asks GitHub, in the background, for
// the latest release's number, and when it is newer than this build says so once the viewer has left
// the screen, with the command that updates this copy. scribe updates only when asked to. A check
// that fails (offline, no curl) says nothing. `update-check = false` in the config turns it off.
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::atomic::{ensure_dir, write_file_atomic};

/// GitHub redirects this to `RELEASE_TAG` + the latest version; pre-releases do not count. Only the
/// redirect is read: no page is fetched, and GitHub's API (60 requests an hour) is not used.
const LATEST: &str = "https://github.com/mszkarlat/scribe/releases/latest";
const RELEASE_TAG: &str = "https://github.com/mszkarlat/scribe/releases/tag/v";

/// Where a release's files are: this + its version + `/` + the file.
const RELEASE_DOWNLOAD: &str = "https://github.com/mszkarlat/scribe/releases/download/v";

const DAY_SECS: u64 = 24 * 60 * 60;

/// A release's number. Only plain `1.2.3` parses, so nothing else a reply holds is ever printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u64, u64, u64);

impl Version {
    fn parse(text: &str) -> Option<Version> {
        let mut parts = text.split('.').map(|part| {
            let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        });
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// This build's own version: a release's (`0.2.0`) or a pre-release's (`0.2.0-rc.1`), which is older
/// than the release it leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Build {
    text: &'static str,
    version: Version,
    pre_release: bool,
}

impl Build {
    fn parse(text: &'static str) -> Option<Build> {
        let (number, pre_release) = match text.split_once('-') {
            Some((number, _)) => (number, true),
            None => (text, false),
        };
        Some(Build {
            text,
            version: Version::parse(number)?,
            pre_release,
        })
    }

    fn running() -> Option<Build> {
        Build::parse(env!("CARGO_PKG_VERSION"))
    }

    fn older_than(&self, release: Version) -> bool {
        self.version < release || (self.pre_release && self.version == release)
    }
}

impl std::fmt::Display for Build {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.text)
    }
}

/// What is remembered between runs, in `update.json` in the state folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Remembered {
    /// When GitHub was last asked, answered or not, and when the notice was last shown: seconds
    /// since the epoch.
    checked: u64,
    shown: u64,
    /// The latest release GitHub named.
    latest: Option<String>,
}

/// Whether a day has passed since `then`; a time in the future (the clock was set back) counts.
fn day_passed(then: u64, now: u64) -> bool {
    then > now || now - then >= DAY_SECS
}

/// How this copy was installed, as far as its place on disk proves it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Installed {
    Homebrew,
    /// By the release's shell installer, into this folder's `bin`.
    Script(PathBuf),
    /// By cargo, by hand, or not known.
    Other,
}

/// `exe` is this binary with symlinks resolved. Homebrew keeps it under `Cellar/scribe/`. The shell
/// installer leaves a receipt naming the folder whose `bin` it installed to; `cargo install`
/// may have replaced that copy since, which cargo's own list in the same folder shows.
fn installed(exe: &Path, receipt: Option<&str>, cargo_list: Option<&str>) -> Installed {
    let names: Vec<_> = exe.iter().collect();
    if names
        .windows(2)
        .any(|w| w[0] == "Cellar" && w[1] == "scribe")
    {
        return Installed::Homebrew;
    }
    let by_cargo = cargo_list.is_some_and(|list| list.contains("\"scribe "));
    let prefix = receipt
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|json| Some(PathBuf::from(json.get("install_prefix")?.as_str()?)))
        .filter(|prefix| {
            let real = prefix.canonicalize().unwrap_or_else(|_| prefix.clone());
            !by_cargo && exe.parent() == Some(&real.join("bin"))
        });
    prefix.map_or(Installed::Other, Installed::Script)
}

/// How this process's binary was installed; `config_dir` is where the installer puts its receipt.
fn installed_here(config_dir: &Path) -> Installed {
    let Ok(exe) = std::env::current_exe().and_then(|exe| exe.canonicalize()) else {
        return Installed::Other;
    };
    let receipt = std::fs::read_to_string(config_dir.join("scribe-receipt.json")).ok();
    let cargo_list = exe
        .ancestors()
        .nth(2)
        .and_then(|prefix| std::fs::read_to_string(prefix.join(".crates.toml")).ok());
    installed(&exe, receipt.as_deref(), cargo_list.as_deref())
}

fn notice(latest: Version, current: Build, installed: &Installed) -> String {
    let how = match installed {
        Installed::Homebrew => "To update: brew upgrade mszkarlat/tap/scribe".to_string(),
        Installed::Script(_) => "To update: scribe update".to_string(),
        Installed::Other => format!("Get it from {RELEASE_TAG}{latest}"),
    };
    format!("scribe {latest} is available (this is {current}).\n{how}")
}

/// `scribe update`: install the latest release over this copy when the shell installer put it
/// there, by running that release's installer for the same folder. Ok says what was done; Err why
/// nothing was, with the command or link to use for a copy scribe must not replace (Homebrew's,
/// cargo's).
pub fn update_now(config_dir: &Path) -> Result<String, String> {
    let current = Build::running().ok_or_else(|| {
        let running = env!("CARGO_PKG_VERSION");
        format!("scribe: cannot read this build's version, {running}")
    })?;
    let latest = ask_github().ok_or(
        "scribe: cannot find the latest release: GitHub did not answer (scribe asks it through curl)",
    )?;
    if !current.older_than(latest) {
        return Ok(format!(
            "scribe {current} is up to date (the latest release is {latest})."
        ));
    }
    let installed = installed_here(config_dir);
    let Installed::Script(prefix) = &installed else {
        return Err(notice(latest, current, &installed));
    };
    run_installer(latest, prefix).map_err(|e| format!("scribe: not updated: {e}"))?;
    // The installer's word is not enough: ask the copy now in place.
    let binary = prefix.join("bin").join("scribe");
    let answer = Command::new(&binary)
        .arg("--version")
        .output()
        .map_err(|e| format!("scribe: the new {} does not run: {e}", binary.display()))?;
    if String::from_utf8_lossy(&answer.stdout).trim() != format!("scribe {latest}") {
        return Err(format!(
            "scribe: the installer ended, but {} is not scribe {latest}",
            binary.display()
        ));
    }
    Ok(format!("Updated scribe {current} to {latest}."))
}

/// Download the release's installer whole, so one cut short is never run, then run it. Its output
/// is the user's to see.
fn run_installer(version: Version, prefix: &Path) -> Result<(), String> {
    let url = format!("{RELEASE_DOWNLOAD}{version}/scribe-installer.sh");
    let script = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", "=https", "--max-time", "60", &url])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !script.status.success() || script.stdout.is_empty() {
        return Err(format!("cannot download {url}"));
    }
    let mut sh = Command::new("sh")
        // The folder this copy is in, whatever $CARGO_HOME says now.
        .env("SCRIBE_INSTALL_DIR", prefix)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("sh: {e}"))?;
    let written = sh
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(&script.stdout));
    let status = sh.wait().map_err(|e| format!("sh: {e}"))?;
    if !status.success() {
        return Err(format!("the installer failed ({status})"));
    }
    match written {
        // An installer that ends before its last byte is read has still succeeded.
        Some(Err(e)) if e.kind() != io::ErrorKind::BrokenPipe => Err(format!("sh: {e}")),
        _ => Ok(()),
    }
}

/// The version in the address GitHub redirects `LATEST` to.
fn version_of(redirect: &str) -> Option<Version> {
    Version::parse(redirect.trim().strip_prefix(RELEASE_TAG)?)
}

/// Ask GitHub for the latest release, through curl: scribe has no HTTPS of its own, and the shell
/// installer needs curl anyway. In its own process group, so a Ctrl-C never reaches it.
fn ask_github() -> Option<Version> {
    let output = Command::new("curl")
        .args(["--silent", "--head", "--proto", "=https"])
        .args(["--max-time", "10", "--output", "/dev/null"])
        .args(["--write-out", "%{redirect_url}", LATEST])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .output()
        .ok()?;
    version_of(std::str::from_utf8(&output.stdout).ok()?)
}

/// One run's check: started with the viewer, finished once it has left the screen.
pub struct UpdateCheck {
    path: PathBuf,
    remembered: Remembered,
    /// The answer, when GitHub was asked in this run.
    answer: Option<Receiver<Option<Version>>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl UpdateCheck {
    /// Read what earlier runs found, and ask GitHub in the background if none did in the last day.
    pub fn start(state_dir: &Path) -> UpdateCheck {
        let path = state_dir.join("update.json");
        // Missing or damaged, it is only a day's memory: start over.
        let remembered: Remembered = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let answer = day_passed(remembered.checked, now_secs()).then(|| {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                // The viewer may have quit without waiting: then nobody takes the answer.
                let _ = tx.send(ask_github());
            });
            rx
        });
        UpdateCheck {
            path,
            remembered,
            answer,
        }
    }

    /// The notice to print, at most once a day. Never waits: with no answer yet, the next run asks
    /// again. Err when what was found cannot be remembered.
    pub fn finish(self, config_dir: &Path) -> io::Result<Option<String>> {
        let answer = self.answer.and_then(|rx| rx.try_recv().ok());
        let current = Build::running();
        let (after, newer) = settle(&self.remembered, answer, current, now_secs());
        if after != self.remembered {
            if let Some(dir) = self.path.parent() {
                ensure_dir(dir)?;
            }
            let json = serde_json::to_vec(&after).map_err(io::Error::other)?;
            write_file_atomic(&self.path, &json)?;
        }
        Ok(newer
            .zip(current)
            .map(|(latest, current)| notice(latest, current, &installed_here(config_dir))))
    }
}

/// What to remember after a run, and the newer version to tell of, if it is due. `answer`: None when
/// GitHub was not asked or has not answered, Some(None) when asking failed.
fn settle(
    before: &Remembered,
    answer: Option<Option<Version>>,
    current: Option<Build>,
    now: u64,
) -> (Remembered, Option<Version>) {
    let mut after = before.clone();
    if let Some(found) = answer {
        after.checked = now;
        // A failed check keeps what an earlier one found.
        after.latest = found.map(|v| v.to_string()).or(after.latest);
    }
    let latest = after.latest.as_deref().and_then(Version::parse);
    let newer = latest.filter(|latest| current.is_some_and(|current| current.older_than(*latest)));
    let due = newer.filter(|_| day_passed(after.shown, now));
    if due.is_some() {
        after.shown = now;
    }
    (after, due)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2: Version = Version(0, 2, 0);

    fn build(text: &'static str) -> Build {
        Build::parse(text).unwrap()
    }

    #[test]
    fn versions_compare_as_numbers_and_only_plain_ones_parse() {
        assert!(Version::parse("0.10.0") > Version::parse("0.9.9"));
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.3-rc.1",
            "+1.2.3",
            "1..3",
            "1.2.\x1b[31m3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert!(Build::running().is_some());
    }

    #[test]
    fn a_pre_release_is_older_than_its_release_and_newer_than_the_one_before() {
        let candidate = build("0.2.0-rc.1");
        assert!(candidate.older_than(V2));
        assert!(!candidate.older_than(Version(0, 1, 9)));
        assert!(candidate.older_than(Version(0, 2, 1)));
        assert!(!build("0.2.0").older_than(V2));
        assert_eq!(Build::parse("next-rc.1"), None);

        let found = Some(Some(V2));
        let (_, told) = settle(&Remembered::default(), found, Some(candidate), DAY_SECS);
        assert_eq!(told, Some(V2));
        assert!(
            notice(V2, candidate, &Installed::Homebrew)
                .starts_with("scribe 0.2.0 is available (this is 0.2.0-rc.1).")
        );
    }

    #[test]
    fn only_this_repositorys_release_address_names_a_version() {
        assert_eq!(version_of(&format!("{RELEASE_TAG}0.2.0")), Some(V2));
        for bad in [
            "",
            "https://github.com/mszkarlat/scribe/releases",
            "https://example.com/releases/tag/v9.0.0",
        ] {
            assert_eq!(version_of(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_newer_release_is_told_of_once_a_day_until_updated() {
        let now = 10 * DAY_SECS;
        let (found, told) = settle(
            &Remembered::default(),
            Some(Some(V2)),
            Some(build("0.1.0")),
            now,
        );
        assert_eq!(told, Some(V2));
        assert_eq!((found.checked, found.shown), (now, now));
        assert_eq!(
            settle(&found, None, Some(build("0.1.0")), now + 60),
            (found.clone(), None)
        );
        // A day later, offline: still told, from what was found before.
        let (later, told) = settle(&found, Some(None), Some(build("0.1.0")), now + DAY_SECS);
        assert_eq!((told, later.checked), (Some(V2), now + DAY_SECS));
        // Updated: nothing more to say.
        assert_eq!(
            settle(&later, None, Some(build("0.2.0")), now + 3 * DAY_SECS).1,
            None
        );
    }

    #[test]
    fn no_answer_yet_leaves_the_check_due() {
        let before = Remembered::default();
        assert_eq!(
            settle(&before, None, Some(build("0.1.0")), DAY_SECS),
            (before, None)
        );
        assert!(day_passed(100, 50), "the clock was set back");
    }

    #[test]
    fn the_command_fits_how_this_copy_was_installed() {
        let receipt = r#"{"install_prefix":"/no/such/home/.cargo","version":"0.1.0"}"#;
        let cargo = "[v1]\n\"scribe 0.1.0 (path+file:///src/scribe)\" = [\"scribe\"]\n";
        let by_script = || Installed::Script("/no/such/home/.cargo".into());
        let script = Path::new("/no/such/home/.cargo/bin/scribe");
        let brew = Path::new("/opt/homebrew/Cellar/scribe/0.1.0/bin/scribe");
        assert_eq!(installed(brew, Some(receipt), None), Installed::Homebrew);
        assert_eq!(installed(script, Some(receipt), None), by_script());
        assert_eq!(
            installed(
                script,
                Some(receipt),
                Some("[v1]\n\"ripgrep 14.0.0 (x)\" = [\"rg\"]\n")
            ),
            by_script()
        );
        assert_eq!(
            installed(script, Some(receipt), Some(cargo)),
            Installed::Other
        );
        assert_eq!(installed(script, None, None), Installed::Other);
        assert_eq!(
            installed(Path::new("/src/target/debug/scribe"), Some(receipt), None),
            Installed::Other
        );
        assert!(
            notice(V2, build("0.1.0"), &Installed::Homebrew)
                .ends_with("brew upgrade mszkarlat/tap/scribe")
        );
        assert!(notice(V2, build("0.1.0"), &by_script()).ends_with("To update: scribe update"));
        assert!(notice(V2, build("0.1.0"), &Installed::Other).ends_with("/releases/tag/v0.2.0"));
    }
}
