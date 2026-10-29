// The hand-off to the user's editor (`e`): which command to run and how to word the outcome.
// Pure pieces; term/child.rs runs the command.
use crate::term::child::ChildExit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorCommand {
    /// The editor string as the user wrote it ($VISUAL, $EDITOR or `vi`).
    pub editor: String,
    /// The basename of its command word, for the argument rules and messages.
    pub name: String,
    /// Arguments for `sh`: `-c '<editor> "$@"' sh <args...>`, the way git runs editors.
    pub argv: Vec<String>,
}

/// Split a shell word list the way `sh` would for plain words, quotes and backslashes. Only used
/// to find the command word and flags the user passed; `sh` does the real splitting.
pub fn shell_words(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            let end = chars[i + 1..]
                .iter()
                .position(|&d| d == '\'')
                .map(|p| i + 1 + p)
                .unwrap_or(chars.len());
            cur.extend(&chars[i + 1..end]);
            has = true;
            i = end;
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() && "\"\\$`".contains(chars[i + 1]) {
                    i += 1;
                }
                cur.push(chars[i]);
                i += 1;
            }
            has = true;
        } else if c == '\\' && i + 1 < chars.len() {
            i += 1;
            cur.push(chars[i]);
            has = true;
        } else if c.is_whitespace() {
            if has {
                out.push(std::mem::take(&mut cur));
                has = false;
            }
        } else {
            cur.push(c);
            has = true;
        }
        i += 1;
    }
    if has {
        out.push(cur);
    }
    out
}

/// The editor as the user wrote it: $VISUAL, else $EDITOR, else `vi` (empty or blank is unset).
pub fn editor_string(visual: Option<&str>, editor: Option<&str>) -> String {
    let pick = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    pick(visual)
        .or_else(|| pick(editor))
        .unwrap_or_else(|| "vi".to_string())
}

fn is_assignment(word: &str) -> bool {
    let Some(eq) = word.find('=') else {
        return false;
    };
    let name = &word[..eq];
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The program an editor string runs: its first word that is not a leading NAME=value.
pub fn editor_program(editor: &str) -> String {
    shell_words(editor)
        .into_iter()
        .find(|w| !is_assignment(w))
        .unwrap_or_else(|| editor.to_string())
}

/// The editor command for `file` at `line`. Arguments by the command's basename:
/// - `+LINE FILE` by default (vi, vim, nvim, nano, emacs, micro, kak, ...);
/// - VS Code family: `--wait --goto FILE:LINE`; `subl`, `zed`: `--wait FILE:LINE` (no second
///   `--wait` when the user passed `-w` or `--wait`);
/// - helix: `FILE:LINE`.
///
/// The file path is never part of the shell string: it is a positional parameter.
pub fn editor_command(editor: &str, file: &str, line: usize) -> EditorCommand {
    let words = shell_words(editor);
    let program = editor_program(editor);
    let mut name = program
        .rsplit('/')
        .next()
        .unwrap_or(&program)
        .to_lowercase();
    if let Some(stem) = name.strip_suffix(".exe") {
        name = stem.to_string();
    }
    let waits = words.iter().any(|w| w == "-w" || w == "--wait");
    let n = line.max(1);
    let wait: Vec<String> = if waits {
        Vec::new()
    } else {
        vec!["--wait".into()]
    };
    let at = format!("{file}:{n}");
    let args: Vec<String> = match name.as_str() {
        "code" | "code-insiders" | "codium" | "vscodium" | "cursor" => {
            [wait, vec!["--goto".into(), at]].concat()
        }
        "subl" | "zed" => [wait, vec![at]].concat(),
        "hx" | "helix" => vec![at],
        _ => vec![format!("+{n}"), file.to_string()],
    };
    let mut argv = vec![
        "-c".to_string(),
        format!("{editor} \"$@\""),
        "sh".to_string(),
    ];
    argv.extend(args);
    EditorCommand {
        editor: editor.to_string(),
        name,
        argv,
    }
}

/// The status note after the editor returns. `changed`: the file's bytes differ from before the
/// hand-off; `missing`: it could not be read back. `sh` exits 127 for a command it cannot find
/// and 126 for one it cannot run.
pub fn edit_outcome(cmd: &EditorCommand, exit: &ChildExit, changed: bool, missing: bool) -> String {
    let name = &cmd.name;
    let after = if missing {
        "file missing, keeping last render"
    } else if changed {
        "edited"
    } else {
        "no changes"
    };
    match exit {
        ChildExit::Failed(error) => format!("could not start editor \"{name}\": {error}"),
        ChildExit::Signal(signal) => format!("editor \"{name}\" was killed ({signal}); {after}"),
        ChildExit::Code(127) => {
            let edited = if changed { "; edited" } else { "" };
            format!(
                "editor not found: \"{}\" (set $VISUAL or $EDITOR){edited}",
                cmd.editor
            )
        }
        ChildExit::Code(126) => format!("editor \"{name}\" could not be run (permission denied?)"),
        ChildExit::Code(0) => after.to_string(),
        ChildExit::Code(code) => format!("editor \"{name}\" exited with status {code}; {after}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_by_editor() {
        assert_eq!(
            editor_command("nvim", "/a b.md", 12).argv[3..],
            ["+12", "/a b.md"]
        );
        assert_eq!(
            editor_command("code -w", "/f.md", 3).argv[3..],
            ["--goto", "/f.md:3"]
        );
        assert_eq!(
            editor_command("subl", "/f.md", 3).argv[3..],
            ["--wait", "/f.md:3"]
        );
        assert_eq!(
            editor_command("FOO=1 hx", "/f.md", 0).argv[3..],
            ["/f.md:1"]
        );
        assert_eq!(
            editor_command("nvim -u NONE", "/f.md", 1).argv[1],
            "nvim -u NONE \"$@\""
        );
    }

    #[test]
    fn outcomes() {
        let cmd = editor_command("nope-editor", "/f.md", 1);
        assert_eq!(
            edit_outcome(&cmd, &ChildExit::Code(0), false, false),
            "no changes"
        );
        assert_eq!(
            edit_outcome(&cmd, &ChildExit::Code(0), true, false),
            "edited"
        );
        assert_eq!(
            edit_outcome(&cmd, &ChildExit::Code(127), false, false),
            "editor not found: \"nope-editor\" (set $VISUAL or $EDITOR)"
        );
        assert_eq!(
            edit_outcome(&cmd, &ChildExit::Signal("SIGINT".into()), true, false),
            "editor \"nope-editor\" was killed (SIGINT); edited"
        );
        assert_eq!(editor_string(Some("  "), Some("nano")), "nano");
        assert_eq!(editor_string(None, None), "vi");
    }
}
