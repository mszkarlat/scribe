// The config file as the binary reads it: `--config` writes the defaults once and opens the
// editor, piped output keeps to `max-width`, and a broken file stops scribe with status 2.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scribe-cli-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(dir.join("scribe")).unwrap();
    dir
}

fn scribe(config_home: &Path, args: &[&str], stdin: &str, visual: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_scribe"));
    command
        .args(args)
        .env("XDG_CONFIG_HOME", config_home)
        .env("COLUMNS", "80")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(visual) = visual {
        command.env("VISUAL", visual);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn config_writes_the_defaults_once_then_opens_even_a_broken_file() {
    let dir = temp_dir("config");
    let path = dir.join("scribe").join("config.toml");
    let opened = dir.join("opened");
    // The editor records the file it was given (after scribe's +LINE).
    let visual = format!("sh -c 'echo \"$2\" > {}' sh", opened.display());
    let first = scribe(&dir, &["--config"], "", Some(&visual));
    assert!(first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains(&format!("wrote {}", path.display())));
    assert_eq!(
        std::fs::read_to_string(&opened).unwrap().trim(),
        path.to_str().unwrap()
    );
    std::fs::write(&path, "colour = true\n").unwrap();
    let second = scribe(&dir, &["--config"], "", Some(&visual));
    assert!(second.status.success());
    assert!(!String::from_utf8_lossy(&second.stderr).contains("wrote"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "colour = true\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn piped_output_keeps_to_max_width_and_a_broken_config_stops_scribe() {
    let dir = temp_dir("width");
    let path = dir.join("scribe").join("config.toml");
    std::fs::write(&path, "max-width = 30\n").unwrap();
    let ok = scribe(&dir, &["-"], &"word ".repeat(40), None);
    assert!(ok.status.success());
    let widest = String::from_utf8_lossy(&ok.stdout)
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap();
    assert!(widest <= 30, "{widest}");
    std::fs::write(&path, "colour = true\n").unwrap();
    let bad = scribe(&dir, &["-"], "x", None);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown setting \"colour\""));
    std::fs::remove_dir_all(&dir).unwrap();
}
