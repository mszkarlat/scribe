// scribe FILE — terminal markdown reader; other files are shown whole as code.
// cat FILE | scribe (or scribe -) — markdown read from stdin.
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use scribe_md::args::{Args, MAX_WIDTH, Parsed, USAGE, parse_args};
use scribe_md::document::{Doc, parse_file, parse_markdown};
use scribe_md::highlight::Highlighter;
use scribe_md::layout::{Highlighted, LayoutOptions, layout};
use scribe_md::style::text::sanitise;
use scribe_md::ui::run::{Start, ViewerOptions, run_viewer};

/// A failure to report and exit with: file names and system messages are sanitised, so no byte
/// of them reaches the terminal raw.
struct Failure {
    message: String,
    code: u8,
}

impl Failure {
    fn new(message: impl Into<String>, code: u8) -> Failure {
        Failure {
            message: message.into(),
            code,
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // The diagram worker: scribe started by itself to render diagrams in its own process.
    if argv.first().map(String::as_str) == Some("--render-diagram") {
        return match scribe_md::diagram::worker::serve() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("scribe: diagram worker: {e}");
                ExitCode::from(1)
            }
        };
    }
    match run(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("{}", sanitise(&failure.message));
            ExitCode::from(failure.code)
        }
    }
}

fn run(argv: &[String]) -> Result<(), Failure> {
    let args = match parse_args(argv) {
        Parsed::Run(args) => args,
        Parsed::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Parsed::Version => {
            println!("scribe {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Parsed::Error(message) => return Err(Failure::new(format!("{message}\n\n{USAGE}"), 2)),
        Parsed::Config | Parsed::Health => {
            return Err(Failure::new(
                "scribe: --config and --health are not ported to Rust yet",
                2,
            ));
        }
    };
    let stdin_is_tty = io::stdin().is_terminal();
    if args.stdin && stdin_is_tty {
        return Err(Failure::new(
            "scribe: - reads stdin, but stdin is a terminal: pipe something in (cat FILE.md | scribe)",
            2,
        ));
    }
    // `-`, or no argument with something piped in, reads stdin.
    let from_stdin = args.stdin || (args.file.is_none() && !stdin_is_tty && stdin_has_input());
    let stdout_is_tty = io::stdout().is_terminal();
    // No argument in a terminal browses the working folder; otherwise there is nothing to show.
    if args.file.is_none() && !from_stdin && !(stdin_is_tty && stdout_is_tty) {
        return Err(Failure::new(USAGE, 2));
    }
    let target = args.file.clone().unwrap_or_else(|| ".".to_string());
    let folder = !from_stdin && Path::new(&target).is_dir();
    if args.diff && !folder {
        let name = if from_stdin { "stdin" } else { target.as_str() };
        return Err(Failure::new(
            format!(
                "scribe: --diff needs a folder (it lists the files changed against git): {name} is not one"
            ),
            2,
        ));
    }
    if folder && !stdout_is_tty {
        return Err(Failure::new(
            format!(
                "scribe: {target} is a folder: browsing a folder needs a terminal (give a file to print it)"
            ),
            2,
        ));
    }
    let highlighter = Arc::new(Highlighter::new());
    let start = if folder {
        Start::Folder {
            root: PathBuf::from(&target),
            diff: args.diff,
        }
    } else {
        let (doc, source) = read_document(&args, from_stdin, &highlighter)?;
        if !stdout_is_tty {
            return print_piped(&doc, &args, &highlighter);
        }
        let path = (!from_stdin).then(|| PathBuf::from(&target));
        let name = match &path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            None => "stdin".to_string(),
        };
        Start::Document {
            doc,
            source,
            name,
            path,
        }
    };
    let options = ViewerOptions {
        mouse: args.mouse,
        icons: true,
        explorer_width: None,
        restore: args.restore,
        watch: args.watch,
        images: args.images,
        cache: args.cache,
    };
    let leftovers = run_viewer(start, highlighter, &options)
        .map_err(|e| Failure::new(format!("scribe: {e}"), 1))?;
    for warning in leftovers.warnings {
        eprintln!("{}", sanitise(&warning));
    }
    Ok(())
}

/// Something is piped in (`cat f | scribe`) or redirected from a file (`scribe < f.md`). A
/// terminal, /dev/null or a socket is not: reading one would show nothing, or never end.
fn stdin_has_input() -> bool {
    let Ok(meta) = std::fs::metadata("/dev/stdin") else {
        return false;
    };
    let kind = meta.file_type();
    kind.is_fifo() || kind.is_file()
}

/// The document and the text it was parsed from.
fn read_document(
    args: &Args,
    from_stdin: bool,
    highlighter: &Highlighter,
) -> Result<(Doc, String), Failure> {
    if from_stdin {
        let mut source = String::new();
        io::stdin()
            .read_to_string(&mut source)
            .map_err(|e| Failure::new(format!("scribe: cannot read stdin: {e}"), 1))?;
        // No name to go by: stdin is markdown.
        return Ok((parse_markdown(&source), source));
    }
    let target = args.file.as_deref().unwrap_or(".");
    let path = Path::new(target);
    if path.is_dir() {
        return Err(Failure::new(
            format!(
                "scribe: {target} is a folder: browsing a folder needs a terminal (give a file to print it)"
            ),
            2,
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| Failure::new(format!("scribe: cannot read {target}: {e}"), 1))?;
    let source = String::from_utf8_lossy(&bytes).into_owned();
    let doc = parse_file(path, &source, |ext| highlighter.knows_extension(ext));
    Ok((doc, source))
}

/// The width piped output wraps to: `--width` as given, else `$COLUMNS` (capped), else 80.
fn piped_width(args: &Args) -> usize {
    if let Some(width) = args.width {
        return width;
    }
    std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse::<usize>().ok())
        .filter(|&c| c > 0)
        .map(|c| c.min(MAX_WIDTH))
        .unwrap_or(80)
}

fn print_piped(doc: &Doc, args: &Args, highlighter: &Highlighter) -> Result<(), Failure> {
    let color = args.color.unwrap_or(false);
    // Highlighting changes only colours: without colour it is skipped.
    let highlight = |code: &str, lang: &str| -> Option<Highlighted> {
        match highlighter.highlight(code, lang)? {
            Ok(lines) => Some(Arc::new(lines)),
            Err(e) => {
                eprintln!(
                    "scribe: highlighting a {} block stopped: {e}",
                    sanitise(lang)
                );
                None
            }
        }
    };
    let options = LayoutOptions {
        highlight: if color { Some(&highlight) } else { None },
        ..LayoutOptions::new(piped_width(args))
    };
    let lines = layout(doc, &options);
    let rendered: Vec<String> = lines.iter().map(|l| l.render(color)).collect();
    let mut text = rendered.join("\n");
    text.push('\n');
    let mut out = io::stdout().lock();
    let written = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    match written {
        Ok(()) => Ok(()),
        // A reader that stops early (`| head`) closes the pipe: end quietly, as any filter does.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(Failure::new(format!("scribe: cannot write output: {e}"), 1)),
    }
}
