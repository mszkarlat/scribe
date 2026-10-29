// Tab at the `!` prompt: complete the last word, as a command from $PATH when it is in command
// position, else as a file name. Typing only ever happens at the end of the line, so only the
// last word is completed. Quoted words are left alone: completion escapes with backslashes.
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub dir: bool,
}

/// The word Tab completes: everything after the last unescaped space or shell operator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    /// Where the word starts in the line (a byte offset).
    pub start: usize,
    /// The word as typed, backslashes included.
    pub raw: String,
    /// The word as the shell sees it: backslash escapes removed.
    pub value: String,
    /// The first word of a command (line start, or after `|`, `;`, `&`, `(`): a program to run.
    pub command: bool,
}

/// The last word of `line`; None when it is inside quotes, which completion does not handle.
/// A redirection target is a file, so `>` and `<` end a word as a space does.
pub fn last_word(line: &str) -> Option<Word> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let next_start = |k: usize| chars.get(k + 1).map(|(at, _)| *at).unwrap_or(line.len());
    let mut start = 0;
    let mut command = true;
    let mut quote: Option<char> = None;
    let mut k = 0;
    while k < chars.len() {
        let (at, c) = chars[k];
        if c == '\\' && quote != Some('\'') {
            k += 2;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            k += 1;
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            k += 1;
            continue;
        }
        if c.is_whitespace() || c == '<' || c == '>' {
            if at > start {
                command = false;
            }
            start = next_start(k);
            k += 1;
            continue;
        }
        if matches!(c, '|' | ';' | '&' | '(') {
            let prev = if k > 0 { Some(chars[k - 1].1) } else { None };
            let next = chars.get(k + 1).map(|(_, n)| *n);
            // `&>`, `>&` and `>|` are redirections: the word after them is a file.
            let redirect = (c == '&' && (next == Some('>') || prev == Some('>')))
                || (c == '|' && prev == Some('>'));
            if !redirect {
                command = true;
            }
            start = next_start(k);
        }
        k += 1;
    }
    let raw = &line[start.min(line.len())..];
    // Inside quotes, or a word with quotes in it: completion only writes backslash escapes.
    if quote.is_some() || has_bare_quote(raw) {
        return None;
    }
    Some(Word {
        start,
        raw: raw.to_string(),
        value: unescape(raw),
        command,
    })
}

/// A quote not right after a backslash.
fn has_bare_quote(raw: &str) -> bool {
    let mut prev: Option<char> = None;
    for c in raw.chars() {
        if (c == '\'' || c == '"') && prev != Some('\\') {
            return true;
        }
        prev = Some(c);
    }
    false
}

/// Backslash escapes removed: `\x` is `x` (a backslash before a line break stays).
fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && next != '\n'
        {
            out.push(next);
            chars.next();
            continue;
        }
        out.push(c);
    }
    out
}

/// `value` split at its last `/`: the folder part (with the slash) and the name being typed.
pub fn split_path(value: &str) -> (&str, &str) {
    match value.rfind('/') {
        Some(slash) => (&value[..=slash], &value[slash + 1..]),
        None => ("", value),
    }
}

/// A name as one shell word: each character the shell treats specially gets a backslash.
pub fn escape_word(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_whitespace() || "'\"\\$`!&|;<>(){}[]*?#~^".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The longest start all `names` share, cut between characters.
pub fn common_prefix(names: &[&str]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let mut prefix: Vec<char> = first.chars().collect();
    for name in names {
        let n = prefix
            .iter()
            .zip(name.chars())
            .take_while(|(a, b)| **a == *b)
            .count();
        prefix.truncate(n);
    }
    prefix.into_iter().collect()
}

/// Whether Tab offers `name` for the typed `base`: it starts with it, it is hidden only when the
/// base starts with a dot, and it has no control character (a newline cannot be written with a
/// backslash: the shell reads backslash-newline as nothing).
pub fn offered(name: &str, base: &str) -> bool {
    if !name.starts_with(base) {
        return false;
    }
    if name.starts_with('.') && !base.starts_with('.') {
        return false;
    }
    !name.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completed {
    /// The line with the word completed (unchanged when nothing matches).
    pub line: String,
    /// With more than one match, their names (folders with a trailing `/`), to show.
    pub matches: Vec<String>,
}

/// Complete `word` (the last of `line`) from `candidates`, the entries of the folder it points
/// into or the commands on $PATH. One match is filled in whole, a folder with `/` after it,
/// anything else with a space; several are filled in as far as they agree.
pub fn complete_line(line: &str, word: &Word, candidates: &[Candidate]) -> Completed {
    let (_, base) = split_path(&word.value);
    let raw_dir = match word.raw.rfind('/') {
        Some(slash) => &word.raw[..=slash],
        None => "",
    };
    let mut hits: Vec<&Candidate> = candidates
        .iter()
        .filter(|c| offered(&c.name, base))
        .collect();
    hits.sort_by(|a, b| a.name.cmp(&b.name));
    let before = format!("{}{raw_dir}", &line[..word.start]);
    match hits.as_slice() {
        [] => Completed {
            line: line.to_string(),
            matches: Vec::new(),
        },
        [hit] => {
            let after = if hit.dir { "/" } else { " " };
            Completed {
                line: format!("{before}{}{after}", escape_word(&hit.name)),
                matches: Vec::new(),
            }
        }
        _ => {
            let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
            let prefix = common_prefix(&names);
            // The typed word is replaced only when the shared prefix adds to it: the user's own
            // escapes stay.
            let completed = if prefix.chars().count() > base.chars().count() {
                format!("{before}{}", escape_word(&prefix))
            } else {
                line.to_string()
            };
            let matches = hits
                .iter()
                .map(|h| {
                    if h.dir {
                        format!("{}/", h.name)
                    } else {
                        h.name.clone()
                    }
                })
                .collect();
            Completed {
                line: completed,
                matches,
            }
        }
    }
}

/// `~` or `~/…` at the start of a folder part, as the shell expands it.
fn expand_home(dir: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return PathBuf::from(dir);
    };
    if dir == "~" {
        return home.to_path_buf();
    }
    match dir.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(dir),
    }
}

/// Errors that mean "nothing to offer here": a folder that is not there (yet) or not readable.
fn nothing_here(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::PermissionDenied
    ) || e.raw_os_error() == Some(libc::ELOOP)
}

/// The entries of the folder `word` points into (relative to `cwd`) that Tab would offer,
/// symlinks to folders as folders. Only those are looked at: a folder of many links is not stat'ed whole.
pub fn file_candidates(word: &Word, cwd: &Path, home: Option<&Path>) -> io::Result<Vec<Candidate>> {
    let (dir, base) = split_path(&word.value);
    let folder = cwd.join(expand_home(dir, home));
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if nothing_here(&e) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !offered(&name, base) {
            continue;
        }
        let kind = entry.file_type()?;
        if !kind.is_symlink() {
            out.push(Candidate {
                name,
                dir: kind.is_dir(),
            });
            continue;
        }
        match std::fs::metadata(entry.path()) {
            Ok(meta) => out.push(Candidate {
                name,
                dir: meta.is_dir(),
            }),
            // A dangling or looping link is offered as a file: a name the user may still want (to rm it).
            Err(e)
                if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ELOOP) =>
            {
                out.push(Candidate { name, dir: false })
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Every program name in the folders of `path` ($PATH), each once. Not checked for the execute bit.
pub fn command_candidates(path: Option<&str>) -> io::Result<Vec<Candidate>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for folder in path.unwrap_or("").split(':').filter(|f| !f.is_empty()) {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(e) if nothing_here(&e) => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let kind = entry.file_type()?;
            if !(kind.is_file() || kind.is_symlink()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if seen.insert(name.clone()) {
                out.push(Candidate { name, dir: false });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Candidate {
        Candidate {
            name: name.into(),
            dir: false,
        }
    }

    fn folder(name: &str) -> Candidate {
        Candidate {
            name: name.into(),
            dir: true,
        }
    }

    /// Complete `line` against `candidates`, as Tab does.
    fn tab(line: &str, candidates: &[Candidate]) -> Completed {
        let word = last_word(line).expect("a word");
        complete_line(line, &word, candidates)
    }

    fn word(line: &str) -> (usize, String, bool) {
        let w = last_word(line).expect("a word");
        (w.start, w.value, w.command)
    }

    #[test]
    fn a_command_at_the_start_and_after_an_operator_else_a_file() {
        assert_eq!(word("gi"), (0, "gi".into(), true));
        assert_eq!(word("git ad"), (4, "ad".into(), false));
        assert_eq!(word("ls | gr").1, "gr");
        assert!(word("ls | gr").2);
        assert!(word("make && ec").2);
        assert_eq!(word("ls "), (3, String::new(), false));
        assert!(!word("echo x >ou").2);
        assert_eq!(word("make &>ou").1, "ou");
        assert!(!word("make &>ou").2);
        assert!(!word("echo x >|ou").2);
    }

    #[test]
    fn escaped_spaces_stay_in_the_word_and_quoted_words_are_left_alone() {
        let w = last_word("cat my\\ fi").unwrap();
        assert_eq!(
            (w.start, w.raw.as_str(), w.value.as_str()),
            (4, "my\\ fi", "my fi")
        );
        assert_eq!(last_word("cat \"my fi"), None);
        assert_eq!(word("rm \"$f\" && ca"), (11, "ca".into(), true));
    }

    #[test]
    fn one_match_is_filled_in_whole() {
        assert_eq!(
            tab("cd sr", &[folder("src"), file("README.md")]).line,
            "cd src/"
        );
        assert_eq!(
            tab("cat REA", &[folder("src"), file("README.md")]).line,
            "cat README.md "
        );
    }

    #[test]
    fn several_matches_are_filled_in_as_far_as_they_agree_and_listed() {
        assert_eq!(
            tab(
                "cat fi",
                &[file("file10.md"), file("file2.md"), folder("fixtures")]
            ),
            Completed {
                line: "cat fi".into(),
                matches: vec!["file10.md".into(), "file2.md".into(), "fixtures/".into()]
            }
        );
        assert_eq!(
            tab("cat f", &[file("file10.md"), file("file2.md")]),
            Completed {
                line: "cat file".into(),
                matches: vec!["file10.md".into(), "file2.md".into()]
            }
        );
    }

    #[test]
    fn completes_inside_the_folder_typed_and_escapes_what_the_shell_would_split() {
        assert_eq!(
            tab("cat docs/gu", &[file("guide.md")]).line,
            "cat docs/guide.md "
        );
        assert_eq!(
            tab("rm my\\ fi", &[file("my file.md")]).line,
            "rm my\\ file.md "
        );
        assert_eq!(
            escape_word("it's $HOME & (x)"),
            "it\\'s\\ \\$HOME\\ \\&\\ \\(x\\)"
        );
    }

    #[test]
    fn characters_outside_the_basic_plane_stay_whole() {
        assert_eq!(escape_word("a😀1 é.md"), "a😀1\\ é.md");
        assert_eq!(
            tab("cat a", &[file("a😀1"), file("a😁2")]),
            Completed {
                line: "cat a".into(),
                matches: vec!["a😀1".into(), "a😁2".into()]
            }
        );
        assert_eq!(
            tab("cat a😀", &[file("a😀1"), file("a😀2")]).line,
            "cat a😀"
        );
    }

    #[test]
    fn typed_escapes_stay_and_a_name_with_a_newline_is_never_offered() {
        assert_eq!(
            tab("cat my\\ f", &[file("my file1"), file("my file2")]).line,
            "cat my\\ file"
        );
        assert_eq!(tab("cat a", &[file("a\nb"), file("ab")]).line, "cat ab ");
    }

    #[test]
    fn hidden_names_only_after_a_dot_and_no_match_leaves_the_line() {
        assert_eq!(tab("cat ", &[file(".env"), file("a.md")]).line, "cat a.md ");
        assert_eq!(
            tab("cat .e", &[file(".env"), file("a.md")]).line,
            "cat .env "
        );
        assert_eq!(
            tab("cat zz", &[file("a.md")]),
            Completed {
                line: "cat zz".into(),
                matches: Vec::new()
            }
        );
    }

    #[test]
    fn reads_the_folder_the_word_points_into_and_each_program_once() {
        let dir = std::env::temp_dir().join(format!("scribe-complete-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/guide.md"), "").unwrap();
        let link = dir.join("link");
        if !link.exists() {
            std::os::unix::fs::symlink(dir.join("docs"), &link).unwrap();
        }
        let mut listed = file_candidates(&last_word("ls ").unwrap(), &dir, None).unwrap();
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(listed, [folder("docs"), folder("link")]);
        assert_eq!(
            file_candidates(&last_word("ls docs/g").unwrap(), &dir, None).unwrap(),
            [file("guide.md")]
        );
        assert_eq!(
            file_candidates(&last_word("ls ~/g").unwrap(), &dir, Some(&dir.join("docs"))).unwrap(),
            [file("guide.md")]
        );
        assert!(
            file_candidates(&last_word("ls nope/").unwrap(), &dir, None)
                .unwrap()
                .is_empty()
        );

        let (a, b) = (dir.join("bin-a"), dir.join("bin-b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("tool"), "").unwrap();
        std::fs::write(b.join("tool"), "").unwrap();
        std::fs::write(b.join("other"), "").unwrap();
        let path = format!(
            "{}:{}:{}",
            a.display(),
            b.display(),
            dir.join("missing").display()
        );
        let mut names: Vec<String> = command_candidates(Some(&path))
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        names.sort();
        assert_eq!(names, ["other", "tool"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
