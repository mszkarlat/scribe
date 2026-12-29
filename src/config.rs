// The config file: $XDG_CONFIG_HOME/scribe/config.toml (default ~/.config/scribe/config.toml).
// Preferences that are also flags (a flag can only turn one off), a width cap, the explorer's
// width, the folders the finder skips outside git, and key remaps. Checked strictly: an unknown
// setting or a wrong type is an error naming the file, never ignored.
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::args::MAX_WIDTH;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub mouse: bool,
    pub images: bool,
    pub watch: bool,
    pub restore: bool,
    /// Start with long lines wrapped (`w` toggles it).
    pub wrap: bool,
    /// Nerd Font file-type icons in the explorer.
    pub icons: bool,
    /// Ask GitHub once a day whether a newer release is out (see `update.rs`).
    pub update_check: bool,
    /// The widest the document is laid out, in columns; None fills the pane.
    pub max_width: Option<usize>,
    /// The explorer's width in columns at start; None: 40, as Neovim's explorer.
    pub explorer_width: Option<usize>,
    /// Folder names the finder does not walk into outside a git repo (Tab in the finder lists them
    /// too).
    pub skip_folders: Vec<String>,
    /// Where the project box (`p`) looks for git projects: absolute paths, or `~` / `~/...` for
    /// the home folder (see `expand_roots`).
    pub project_roots: Vec<String>,
    /// Remapped keys: the key pressed → the built-in key it acts as.
    pub keys: HashMap<String, String>,
}

/// `skip-folders` unless the config sets it: caches, toolchains, build output and the macOS
/// Library, which make up most of a home folder and hold nothing worth finding by name.
pub const DEFAULT_SKIP_FOLDERS: [&str; 8] = [
    "Library",
    ".cache",
    ".cargo",
    ".rustup",
    ".npm",
    ".Trash",
    "node_modules",
    "target",
];

impl Default for Config {
    fn default() -> Config {
        Config {
            mouse: true,
            images: true,
            watch: true,
            restore: true,
            wrap: true,
            icons: true,
            update_check: true,
            max_width: None,
            explorer_width: None,
            skip_folders: DEFAULT_SKIP_FOLDERS.iter().map(|s| s.to_string()).collect(),
            project_roots: vec!["~".to_string()],
            keys: HashMap::new(),
        }
    }
}

const SWITCHES: [&str; 7] = [
    "mouse",
    "images",
    "watch",
    "restore",
    "wrap",
    "icons",
    "update-check",
];
pub const SETTINGS: [&str; 12] = [
    "mouse",
    "images",
    "watch",
    "restore",
    "wrap",
    "icons",
    "update-check",
    "max-width",
    "explorer-width",
    "skip-folders",
    "project-roots",
    "keys",
];

/// Keys with a name, as the key decoder names them; any other key is one printable character.
const NAMED_KEYS: [&str; 15] = [
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pgup",
    "pgdn",
    "delete",
    "escape",
    "enter",
    "tab",
    "backspace",
    // The mouse's back / forward buttons.
    "back",
    "forward",
];

/// What `scribe --config` writes when there is no config file: every setting, commented out at
/// its default.
pub const CONFIG_TEMPLATE: &str = r#"# scribe's config. Every setting is optional; remove the # to change one.
# A flag can only turn a preference off: --no-mouse wins over mouse = true.

# mouse = true      # false: as --no-mouse
# images = true     # false: as --no-images
# watch = true      # false: as --no-watch
# restore = true    # false: as --no-restore
# wrap = true       # false: start in no-wrap mode (w still toggles it)
# icons = true      # false: no file-type icons in the explorer (they need a Nerd Font; scribe --health shows one)
# update-check = true  # false: never ask GitHub whether a newer scribe is out (asked at most once a day)
# max-width = 100   # lay the document out at most this many columns wide (default: fill the pane)
# explorer-width = 30  # the explorer's width in columns at start (default: 40, as Neovim's explorer); < and > change it
# skip-folders = ["Library", ".cache", ".cargo", ".rustup", ".npm", ".Trash", "node_modules", "target"]
#                   # folder names the finder (o, l) does not search outside a git repo, nor the project box (p); Tab in the finder searches all
# project-roots = ["~"]
#                   # where the project box (p) looks for git projects, at any depth (hidden folders skipped)

# [keys]            # a key = the built-in key it acts as
# x = "q"           # x quits
# space = "J"       # space scrolls half a page
"#;

/// Where the config file is: under $XDG_CONFIG_HOME when it is an absolute path (as the spec
/// says), else ~/.config.
pub fn config_path(xdg_config_home: Option<&str>, home: &Path) -> PathBuf {
    let base = match xdg_config_home {
        Some(xdg) if Path::new(xdg).is_absolute() => PathBuf::from(xdg),
        _ => home.join(".config"),
    };
    base.join("scribe").join("config.toml")
}

/// The config path for this process's environment.
pub fn config_path_from_env() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "$HOME is not set"))?;
    let xdg = std::env::var("XDG_CONFIG_HOME").ok();
    Ok(config_path(xdg.as_deref(), &home))
}

/// Write `CONFIG_TEMPLATE` to `path` (and its folder) unless a file is there. Whether it wrote one.
pub fn create_config_file(path: &Path) -> io::Result<bool> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e),
    };
    file.write_all(CONFIG_TEMPLATE.as_bytes())?;
    Ok(true)
}

/// The config at `path`: the defaults when there is no file. A file that cannot be read or is
/// not valid is an error naming it.
pub fn load_config(path: &Path) -> Result<Config, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    parse_config(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse and check a config file's text. Unknown settings are errors, so a typo is never
/// silently ignored.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| e.message().to_string())?;
    if let Some(name) = table.keys().find(|k| !SETTINGS.contains(&k.as_str())) {
        return Err(format!(
            "unknown setting \"{name}\" (known: {})",
            SETTINGS.join(", ")
        ));
    }
    let mut config = Config::default();
    for name in SWITCHES {
        let Some(value) = table.get(name) else {
            continue;
        };
        let Some(on) = value.as_bool() else {
            return Err(format!("{name} must be true or false"));
        };
        match name {
            "mouse" => config.mouse = on,
            "images" => config.images = on,
            "watch" => config.watch = on,
            "restore" => config.restore = on,
            "wrap" => config.wrap = on,
            "icons" => config.icons = on,
            _ => config.update_check = on,
        }
    }
    if let Some(value) = table.get("max-width") {
        let width = columns(value).ok_or("max-width must be a positive whole number of columns")?;
        config.max_width = Some(width.min(MAX_WIDTH));
    }
    if let Some(value) = table.get("explorer-width") {
        let width =
            columns(value).ok_or("explorer-width must be a positive whole number of columns")?;
        config.explorer_width = Some(width);
    }
    if let Some(value) = table.get("skip-folders") {
        config.skip_folders = parse_skip_folders(value)?;
    }
    if let Some(value) = table.get("project-roots") {
        config.project_roots = parse_project_roots(value)?;
    }
    if let Some(value) = table.get("keys") {
        config.keys = parse_keys(value)?;
    }
    Ok(config)
}

/// A positive whole number of columns.
fn columns(value: &toml::Value) -> Option<usize> {
    let n = value.as_integer()?;
    usize::try_from(n).ok().filter(|&n| n >= 1)
}

/// `skip-folders`: a list of folder names, each one name (no `/`); empty skips none.
fn parse_skip_folders(value: &toml::Value) -> Result<Vec<String>, String> {
    let wrong = "skip-folders must be a list of folder names, such as [\"Library\", \"target\"]";
    let Some(items) = value.as_array() else {
        return Err(wrong.into());
    };
    let mut names = Vec::new();
    for item in items {
        let Some(name) = item.as_str() else {
            return Err(wrong.into());
        };
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(format!(
                "skip-folders: \"{name}\" is not a folder name (one name, no /)"
            ));
        }
        names.push(name.to_string());
    }
    Ok(names)
}

/// `project-roots`: a non-empty list of folders, each absolute or starting at `~`.
fn parse_project_roots(value: &toml::Value) -> Result<Vec<String>, String> {
    let wrong = "project-roots must be a list of folders, such as [\"~/code\", \"/srv/repos\"]";
    let Some(items) = value.as_array() else {
        return Err(wrong.into());
    };
    let mut roots = Vec::new();
    for item in items {
        let Some(root) = item.as_str() else {
            return Err(wrong.into());
        };
        let from_home = root == "~" || root.starts_with("~/");
        if !from_home && !Path::new(root).is_absolute() {
            return Err(format!(
                "project-roots: \"{root}\" must be an absolute path or start with ~/"
            ));
        }
        roots.push(root.to_string());
    }
    if roots.is_empty() {
        return Err("project-roots must name at least one folder".into());
    }
    Ok(roots)
}

/// The project roots as paths, `~` read as `home`; an error when one starts at `~` and there is
/// no home folder.
pub fn expand_roots(roots: &[String], home: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    for root in roots {
        let Some(rest) = root.strip_prefix('~') else {
            paths.push(PathBuf::from(root));
            continue;
        };
        let Some(home) = home else {
            return Err(format!(
                "project-roots: \"{root}\" needs $HOME, which is not set"
            ));
        };
        paths.push(home.join(rest.trim_start_matches('/')));
    }
    Ok(paths)
}

/// `[keys]`: each entry is `pressed = "acts-as"`, for example `x = "q"` makes x quit.
fn parse_keys(value: &toml::Value) -> Result<HashMap<String, String>, String> {
    let Some(table) = value.as_table() else {
        return Err("keys must be a table: [keys], then lines such as x = \"q\"".into());
    };
    let mut out = HashMap::new();
    for (pressed, acts_as) in table {
        let Some(acts_as) = acts_as.as_str() else {
            return Err(format!(
                "keys.{pressed} must be a key name in quotes, such as \"q\""
            ));
        };
        out.insert(key_name(pressed)?, key_name(acts_as)?);
    }
    Ok(out)
}

/// A key as the decoder names it: one printable character, `space`, or a named key.
fn key_name(name: &str) -> Result<String, String> {
    if name == "space" {
        return Ok(" ".into());
    }
    if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() {
        return Err(format!(
            "key \"{name}\": digits type search-result numbers and cannot be remapped"
        ));
    }
    if NAMED_KEYS.contains(&name) {
        return Ok(name.into());
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && !c.is_control()
        && c != ' '
    {
        return Ok(name.into());
    }
    Err(format!(
        "\"{name}\" is not a key: use one character, space, or one of {}",
        NAMED_KEYS.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lives_under_xdg_config_home_when_it_is_absolute_else_dot_config() {
        let home = Path::new("/home/u");
        assert_eq!(
            config_path(Some("/x/conf"), home),
            Path::new("/x/conf/scribe/config.toml")
        );
        assert_eq!(
            config_path(Some("relative"), home),
            Path::new("/home/u/.config/scribe/config.toml")
        );
        assert_eq!(
            config_path(None, home),
            Path::new("/home/u/.config/scribe/config.toml")
        );
    }

    #[test]
    fn reads_preferences_widths_and_key_remaps() {
        let c = parse_config(
            "mouse = false\nwrap = false\nicons = false\nupdate-check = false\nmax-width = 100\nexplorer-width = 40\n\n[keys]\nx = \"q\"\nspace = \"d\"\nescape = \"q\"\n",
        )
        .unwrap();
        assert!(
            !c.mouse && !c.wrap && !c.icons && !c.update_check && c.images && c.watch && c.restore
        );
        assert_eq!((c.max_width, c.explorer_width), (Some(100), Some(40)));
        let keys: HashMap<String, String> = [("x", "q"), (" ", "d"), ("escape", "q")]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        assert_eq!(c.keys, keys);
        assert_eq!(parse_config("").unwrap(), Config::default());
        let skipped = parse_config("skip-folders = [\"build\", \".venv\"]").unwrap();
        assert_eq!(skipped.skip_folders, ["build", ".venv"]);
        assert!(
            parse_config("skip-folders = []")
                .unwrap()
                .skip_folders
                .is_empty()
        );
        let roots = parse_config("project-roots = [\"~/code\", \"/srv/repos\"]").unwrap();
        assert_eq!(roots.project_roots, ["~/code", "/srv/repos"]);
        // The template is all commented out: it changes nothing.
        assert_eq!(parse_config(CONFIG_TEMPLATE).unwrap(), Config::default());
    }

    #[test]
    fn project_roots_read_tilde_as_the_home_folder() {
        let roots = ["~".to_string(), "~/code".to_string(), "/srv".to_string()];
        let home = Path::new("/home/me");
        assert_eq!(
            expand_roots(&roots, Some(home)).unwrap(),
            [
                PathBuf::from("/home/me"),
                PathBuf::from("/home/me/code"),
                PathBuf::from("/srv")
            ]
        );
        assert!(
            expand_roots(&roots, None)
                .unwrap_err()
                .contains("needs $HOME")
        );
        assert_eq!(
            expand_roots(&["/srv".to_string()], None).unwrap(),
            [PathBuf::from("/srv")]
        );
    }

    #[test]
    fn rejects_unknown_settings_wrong_types_and_things_that_are_not_keys() {
        let err = |text: &str| parse_config(text).unwrap_err();
        assert!(err("mosue = false").contains("unknown setting \"mosue\""));
        assert!(err("mouse = \"no\"").contains("mouse must be true or false"));
        for w in ["0", "-5", "2.5", "\"80\""] {
            assert!(
                err(&format!("max-width = {w}")).contains("max-width"),
                "{w}"
            );
            assert!(
                err(&format!("explorer-width = {w}")).contains("explorer-width"),
                "{w}"
            );
        }
        assert!(err("skip-folders = \"target\"").contains("must be a list of folder names"));
        assert!(err("skip-folders = [1]").contains("must be a list of folder names"));
        assert!(err("skip-folders = [\"a/b\"]").contains("is not a folder name"));
        assert!(err("project-roots = \"~\"").contains("must be a list of folders"));
        assert!(err("project-roots = []").contains("at least one folder"));
        assert!(err("project-roots = [\"code\"]").contains("absolute path or start with ~/"));
        assert!(err("project-roots = [\"~me\"]").contains("absolute path or start with ~/"));
        assert!(err("keys = \"q\"").contains("keys must be a table"));
        assert!(err("[keys]\nxy = \"q\"").contains("\"xy\" is not a key"));
        assert!(err("[keys]\nx = 1").contains("keys.x must be a key name"));
        assert!(err("[keys]\n5 = \"q\"").contains("digits"));
        assert!(parse_config("mouse = ").is_err());
    }

    #[test]
    fn missing_is_the_defaults_and_broken_names_the_file() {
        let dir = std::env::temp_dir().join(format!("scribe-config-{}", std::process::id()));
        let path = dir.join("scribe").join("config.toml");
        assert_eq!(load_config(&path).unwrap(), Config::default());
        assert!(create_config_file(&path).unwrap());
        assert!(!create_config_file(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), CONFIG_TEMPLATE);
        std::fs::write(&path, "max-width = \"wide\"\n").unwrap();
        assert_eq!(
            load_config(&path).unwrap_err(),
            format!(
                "{}: max-width must be a positive whole number of columns",
                path.display()
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
