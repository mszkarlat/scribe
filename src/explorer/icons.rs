// Nerd Font icons for the explorer's rows (the `icons` setting): a glyph and its colour, picked
// by exact name, then by extension. The glyphs need a Nerd Font in the terminal; without one they
// are boxes.
use super::tree::{RowKind, TreeRow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Icon {
    pub glyph: &'static str,
    /// None: drawn in the row's own colour.
    pub color: Option<u8>,
}

const FOLDER: Icon = Icon {
    glyph: "\u{e5ff}",
    color: Some(4),
};
const FOLDER_OPEN: Icon = Icon {
    glyph: "\u{e5fe}",
    color: Some(4),
};
const FILE: Icon = Icon {
    glyph: "\u{f0214}",
    color: None,
};
const ERROR: Icon = Icon {
    glyph: "\u{f071}",
    color: Some(3),
};
const TS: Icon = Icon {
    glyph: "\u{e628}",
    color: Some(4),
};
const JS: Icon = Icon {
    glyph: "\u{e60c}",
    color: Some(3),
};
const REACT: Icon = Icon {
    glyph: "\u{e7ba}",
    color: Some(6),
};
const JSON_ICON: Icon = Icon {
    glyph: "\u{e60b}",
    color: Some(3),
};
const MARKDOWN: Icon = Icon {
    glyph: "\u{e609}",
    color: Some(15),
};
const TEXT: Icon = Icon {
    glyph: "\u{f0219}",
    color: Some(7),
};
const CONFIG: Icon = Icon {
    glyph: "\u{e615}",
    color: Some(8),
};
const SHELL: Icon = Icon {
    glyph: "\u{e795}",
    color: Some(2),
};
const IMAGE: Icon = Icon {
    glyph: "\u{e60d}",
    color: Some(5),
};
const ARCHIVE: Icon = Icon {
    glyph: "\u{f410}",
    color: Some(3),
};
const LOCK: Icon = Icon {
    glyph: "\u{f023}",
    color: Some(8),
};
const GIT: Icon = Icon {
    glyph: "\u{e702}",
    color: Some(1),
};
const DOCKER: Icon = Icon {
    glyph: "\u{e7b0}",
    color: Some(4),
};
const NPM: Icon = Icon {
    glyph: "\u{e71e}",
    color: Some(1),
};
const LICENSE: Icon = Icon {
    glyph: "\u{e60a}",
    color: Some(3),
};
const MAKE: Icon = Icon {
    glyph: "\u{e779}",
    color: Some(1),
};
const KEY: Icon = Icon {
    glyph: "\u{f084}",
    color: Some(3),
};

/// Folders with their own glyph, as LazyVim's tree draws them.
fn folder_icon(name: &str) -> Option<Icon> {
    let icon = match name {
        ".git" => Icon {
            glyph: "\u{e5fb}",
            color: Some(1),
        },
        ".github" => Icon {
            glyph: "\u{e5fd}",
            color: Some(15),
        },
        "node_modules" => Icon {
            glyph: "\u{e5fa}",
            color: Some(2),
        },
        ".config" => Icon {
            glyph: "\u{e5fc}",
            color: Some(4),
        },
        _ => return None,
    };
    Some(icon)
}

/// Whole file names (lower case), checked before the extension.
fn name_icon(name: &str) -> Option<Icon> {
    let icon = match name {
        "package.json" => NPM,
        "package-lock.json" => LOCK,
        "yarn.lock" => LOCK,
        "pnpm-lock.yaml" => LOCK,
        "cargo.lock" => LOCK,
        "tsconfig.json" => TS,
        "dockerfile" => DOCKER,
        "docker-compose.yml" => DOCKER,
        "docker-compose.yaml" => DOCKER,
        "makefile" => MAKE,
        "license" => LICENSE,
        "license.md" => LICENSE,
        "license.txt" => LICENSE,
        ".gitignore" => GIT,
        ".gitattributes" => GIT,
        ".gitmodules" => GIT,
        ".env" => KEY,
        ".bashrc" => SHELL,
        ".zshrc" => SHELL,
        ".profile" => SHELL,
        _ => return None,
    };
    Some(icon)
}

/// Extensions (lower case, without the dot).
fn extension_icon(name: &str) -> Option<Icon> {
    let icon = match name {
        "ts" => TS,
        "mts" => TS,
        "cts" => TS,
        "js" => JS,
        "mjs" => JS,
        "cjs" => JS,
        "tsx" => REACT,
        "jsx" => REACT,
        "json" => JSON_ICON,
        "jsonc" => JSON_ICON,
        "md" => MARKDOWN,
        "markdown" => MARKDOWN,
        "mdx" => MARKDOWN,
        "txt" => TEXT,
        "rst" => TEXT,
        "toml" => CONFIG,
        "ini" => CONFIG,
        "conf" => CONFIG,
        "cfg" => CONFIG,
        "yml" => Icon {
            glyph: "\u{e615}",
            color: Some(5),
        },
        "yaml" => Icon {
            glyph: "\u{e615}",
            color: Some(5),
        },
        "sh" => SHELL,
        "bash" => SHELL,
        "zsh" => SHELL,
        "fish" => SHELL,
        "py" => Icon {
            glyph: "\u{e606}",
            color: Some(3),
        },
        "rs" => Icon {
            glyph: "\u{e7a8}",
            color: Some(1),
        },
        "go" => Icon {
            glyph: "\u{e627}",
            color: Some(6),
        },
        "c" => Icon {
            glyph: "\u{e61e}",
            color: Some(4),
        },
        "h" => Icon {
            glyph: "\u{e61e}",
            color: Some(5),
        },
        "cpp" => Icon {
            glyph: "\u{e61d}",
            color: Some(4),
        },
        "hpp" => Icon {
            glyph: "\u{e61d}",
            color: Some(5),
        },
        "java" => Icon {
            glyph: "\u{e738}",
            color: Some(1),
        },
        "rb" => Icon {
            glyph: "\u{e791}",
            color: Some(1),
        },
        "php" => Icon {
            glyph: "\u{e608}",
            color: Some(5),
        },
        "lua" => Icon {
            glyph: "\u{e620}",
            color: Some(4),
        },
        "swift" => Icon {
            glyph: "\u{e755}",
            color: Some(1),
        },
        "vim" => Icon {
            glyph: "\u{e62b}",
            color: Some(2),
        },
        "sql" => Icon {
            glyph: "\u{e706}",
            color: Some(7),
        },
        "html" => Icon {
            glyph: "\u{e60e}",
            color: Some(1),
        },
        "css" => Icon {
            glyph: "\u{e749}",
            color: Some(4),
        },
        "scss" => Icon {
            glyph: "\u{e603}",
            color: Some(5),
        },
        "png" => IMAGE,
        "jpg" => IMAGE,
        "jpeg" => IMAGE,
        "gif" => IMAGE,
        "webp" => IMAGE,
        "svg" => IMAGE,
        "ico" => IMAGE,
        "pdf" => Icon {
            glyph: "\u{f1c1}",
            color: Some(1),
        },
        "zip" => ARCHIVE,
        "tar" => ARCHIVE,
        "gz" => ARCHIVE,
        "tgz" => ARCHIVE,
        "7z" => ARCHIVE,
        "lock" => LOCK,
        _ => return None,
    };
    Some(icon)
}

/// A folder's icon: its own glyph by name, else open or closed. A chain of folders (`a/b`) is
/// known by its last.
pub fn folder_icon_for(name: &str, open: bool) -> Icon {
    let last = name.rsplit('/').next().unwrap_or(name);
    folder_icon(last).unwrap_or(if open { FOLDER_OPEN } else { FOLDER })
}

/// A file's icon: by whole name, then extension, else a plain file.
pub fn file_icon(name: &str) -> Icon {
    let name = name.to_lowercase();
    if let Some(icon) = name_icon(&name) {
        return icon;
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => extension_icon(&name[dot + 1..]).unwrap_or(FILE),
        _ => FILE,
    }
}

/// The icon for a row in the tree.
pub fn icon_for(row: &TreeRow) -> Icon {
    match row.kind {
        RowKind::Error => ERROR,
        RowKind::Dir => folder_icon_for(&row.name, row.open),
        RowKind::File => file_icon(&row.name),
    }
}
