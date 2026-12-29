// `scribe update` as the binary runs it, with a fake `curl` on PATH: GitHub is never asked.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A home with this build in `.cargo/bin`, as the shell installer leaves it, and a `curl` that names
/// 99.0.0 as the latest release and serves `installer` as its installer.
fn home(name: &str, installer: &str, receipt: bool) -> PathBuf {
    let home = std::env::temp_dir().join(format!("scribe-update-{name}-{}", std::process::id()));
    if home.exists() {
        std::fs::remove_dir_all(&home).unwrap();
    }
    for dir in ["fake", ".cargo/bin", ".config/scribe"] {
        std::fs::create_dir_all(home.join(dir)).unwrap();
    }
    // cp, not fs::copy: a descriptor this process holds open for writing would make running it fail.
    let copied = Command::new("cp")
        .arg(env!("CARGO_BIN_EXE_scribe"))
        .arg(home.join(".cargo/bin/scribe"))
        .status()
        .unwrap();
    assert!(copied.success());
    if receipt {
        let text = format!(r#"{{"install_prefix":"{}/.cargo"}}"#, home.display());
        std::fs::write(home.join(".config/scribe/scribe-receipt.json"), text).unwrap();
    }
    std::fs::write(home.join("installer"), installer).unwrap();
    let curl = home.join("fake/curl");
    std::fs::write(
        &curl,
        r#"#!/bin/sh
case "$*" in
*releases/latest) printf %s https://github.com/mszkarlat/scribe/releases/tag/v99.0.0 ;;
*/releases/download/v99.0.0/scribe-installer.sh) cat "$HOME/installer" ;;
*) exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    home
}

fn update(home: &Path) -> Output {
    Command::new(home.join(".cargo/bin/scribe"))
        .arg("update")
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .env("CARGO_HOME", "/elsewhere")
        .env("PATH", format!("{}/fake:/usr/bin:/bin", home.display()))
        .output()
        .unwrap()
}

const INSTALLER: &str = r#"
new="$SCRIBE_INSTALL_DIR/bin/new"
printf '#!/bin/sh\necho scribe 99.0.0\n' > "$new" && chmod +x "$new" && mv "$new" "$SCRIBE_INSTALL_DIR/bin/scribe"
"#;

#[test]
fn an_installer_copy_is_replaced_where_it_is() {
    let home = home("script", INSTALLER, true);
    let out = update(&home);
    let (stdout, stderr) = (
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(out.status.success(), "{stderr}");
    assert!(stdout.contains(" to 99.0.0."), "{stdout}");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_failed_installer_is_an_error() {
    for (name, installer, says) in [
        ("fails", "exit 3", "the installer failed"),
        ("nothing", "true", "is not scribe 99.0.0"),
        ("empty", "", "cannot download"),
    ] {
        let home = home(name, installer, true);
        let out = update(&home);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{name}: {stderr}");
        assert!(stderr.contains(says), "{name}: {stderr}");
        std::fs::remove_dir_all(&home).unwrap();
    }
}

#[test]
fn a_copy_the_installer_did_not_make_is_left_alone() {
    let home = home("other", INSTALLER, false);
    let out = update(&home);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("releases/tag/v99.0.0"), "{stderr}");
    let kept = std::fs::read(home.join(".cargo/bin/scribe")).unwrap();
    assert!(kept == std::fs::read(env!("CARGO_BIN_EXE_scribe")).unwrap());
    std::fs::remove_dir_all(&home).unwrap();
}
