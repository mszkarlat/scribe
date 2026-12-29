// Command-line arguments: parsed into a result, never exiting, so the rules have unit tests.

pub const USAGE: &str = include_str!("usage.txt");

/// The widest layout accepted: past this a rule or a frame row is pure padding.
pub const MAX_WIDTH: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub file: Option<String>,
    /// Read the document from stdin (`-`, or no file with stdin piped in: the caller decides that).
    pub stdin: bool,
    pub width: Option<usize>,
    pub mouse: bool,
    pub watch: bool,
    pub restore: bool,
    pub images: bool,
    pub cache: bool,
    pub color: Option<bool>,
    pub timing: bool,
    /// `--diff`: open the folder in `d`. Only for a folder: the caller checks.
    pub diff: bool,
}

impl Default for Args {
    fn default() -> Args {
        Args {
            file: None,
            stdin: false,
            width: None,
            mouse: true,
            watch: true,
            restore: true,
            images: true,
            cache: true,
            color: None,
            timing: false,
            diff: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Run(Args),
    Help,
    Version,
    /// `--config`: open the config file in the editor.
    Config,
    /// `--health`: check what scribe needs and uses, and print it.
    Health,
    /// `scribe update`: install the latest release over this copy.
    Update,
    /// A usage error: print the message to stderr and exit with status 2.
    Error(String),
}

/// A width is a positive whole number; anything else (missing, empty, `abc`, `0`, `2.5`) is an error.
fn parse_width(value: Option<&str>) -> Result<usize, String> {
    let Some(value) = value else {
        return Err("option --width needs a value (a positive whole number of columns)".into());
    };
    let digits =
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) && !value.starts_with('0');
    if !digits {
        return Err(format!(
            "invalid --width value \"{value}\": expected a positive whole number of columns"
        ));
    }
    // Too many digits for a usize is still a valid (huge) width: it is capped.
    Ok(value.parse::<usize>().unwrap_or(MAX_WIDTH).min(MAX_WIDTH))
}

/// Parse argv (without the program name). `--` ends the options: what follows is the file, even
/// if it starts with `-`. One file only: a second one is an error rather than silently replacing
/// the first. A missing file is left to the caller. `update` alone is the command, also where a
/// file has that name: `./update` or `-- update` shows the file.
pub fn parse_args(argv: &[String]) -> Parsed {
    if argv == ["update"] {
        return Parsed::Update;
    }
    let mut a = Args::default();
    let mut options = true;
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        i += 1;
        // `-` is stdin; after `--` it is a file named `-`.
        let is_stdin = options && arg == "-";
        if is_stdin || !options || !arg.starts_with('-') {
            let had = if a.stdin {
                Some("-".to_string())
            } else {
                a.file.clone()
            };
            if let Some(had) = had {
                return Parsed::Error(format!(
                    "only one file can be shown (got \"{had}\" and \"{arg}\")"
                ));
            }
            if is_stdin {
                a.stdin = true;
            } else {
                a.file = Some(arg.to_string());
            }
            continue;
        }
        match arg {
            "--" => options = false,
            "-h" | "--help" => return Parsed::Help,
            "-v" | "--version" => return Parsed::Version,
            "--config" => return Parsed::Config,
            "--health" => return Parsed::Health,
            "--no-mouse" => a.mouse = false,
            "--no-watch" => a.watch = false,
            "--no-restore" => a.restore = false,
            "--no-images" => a.images = false,
            "--no-cache" => a.cache = false,
            "--color" => a.color = Some(true),
            "--no-color" => a.color = Some(false),
            "--timing" => a.timing = true,
            "--diff" => a.diff = true,
            "--width" => {
                let value = argv.get(i).map(String::as_str);
                i += 1;
                match parse_width(value) {
                    Ok(w) => a.width = Some(w),
                    Err(message) => return Parsed::Error(message),
                }
            }
            _ if arg.starts_with("--width=") => match parse_width(Some(&arg["--width=".len()..])) {
                Ok(w) => a.width = Some(w),
                Err(message) => return Parsed::Error(message),
            },
            _ => return Parsed::Error(format!("unknown option: {arg}")),
        }
    }
    Parsed::Run(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Parsed {
        parse_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_file_and_options() {
        let Parsed::Run(a) = parse(&["--width", "60", "a.md", "--no-mouse"]) else {
            panic!("expected run")
        };
        assert_eq!(a.file.as_deref(), Some("a.md"));
        assert_eq!(a.width, Some(60));
        assert!(!a.mouse);
    }

    #[test]
    fn update_alone_is_the_command_and_a_file_of_that_name_can_be_shown() {
        assert_eq!(parse(&["update"]), Parsed::Update);
        for (args, file) in [
            (&["./update"][..], "./update"),
            (&["--", "update"], "update"),
        ] {
            let Parsed::Run(a) = parse(args) else {
                panic!("expected run")
            };
            assert_eq!(a.file.as_deref(), Some(file));
        }
    }

    #[test]
    fn widths_are_positive_whole_numbers_capped() {
        assert!(matches!(parse(&["--width=0"]), Parsed::Error(_)));
        assert!(matches!(parse(&["--width", "2.5"]), Parsed::Error(_)));
        assert!(matches!(parse(&["--width"]), Parsed::Error(_)));
        let Parsed::Run(a) = parse(&["--width=99999999999999999999999"]) else {
            panic!("expected run")
        };
        assert_eq!(a.width, Some(MAX_WIDTH));
    }

    #[test]
    fn double_dash_ends_options_and_one_file_only() {
        let Parsed::Run(a) = parse(&["--", "-x.md"]) else {
            panic!("expected run")
        };
        assert_eq!(a.file.as_deref(), Some("-x.md"));
        assert_eq!(
            parse(&["a", "b"]),
            Parsed::Error("only one file can be shown (got \"a\" and \"b\")".into())
        );
        assert_eq!(
            parse(&["-", "b"]),
            Parsed::Error("only one file can be shown (got \"-\" and \"b\")".into())
        );
        assert_eq!(
            parse(&["--bogus"]),
            Parsed::Error("unknown option: --bogus".into())
        );
    }
}
