// scribe FILE — terminal markdown reader; other files are shown whole as code.
// cat FILE | scribe (or scribe -) — markdown read from stdin.
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Instant;

use scribe::args::{Args, MAX_WIDTH, Parsed, USAGE, parse_args};
use scribe::config::{config_path_from_env, create_config_file, expand_roots, load_config};
use scribe::document::{Doc, parse_file, parse_markdown};
use scribe::health::{gather_facts, health_checks, health_exit_code, health_report};
use scribe::highlight::Highlighter;
use scribe::layout::{Highlighted, LayoutOptions, layout};
use scribe::nav::editor::{editor_command, editor_string};
use scribe::nav::state::state_dir;
use scribe::style::text::sanitise;
use scribe::ui::run::{Leftovers, Start, ViewerOptions, run_viewer};
use scribe::update::{UpdateCheck, update_now};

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
    let started = Instant::now();
    // An argument that is not UTF-8 (a file name on Linux) is refused, never a panic.
    let argv: Vec<String> = match std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect::<Result<_, _>>()
    {
        Ok(argv) => argv,
        Err(bad) => {
            eprintln!(
                "scribe: an argument is not UTF-8, which scribe cannot use yet: {}",
                sanitise(&bad.to_string_lossy())
            );
            return ExitCode::from(2);
        }
    };
    // The diagram worker: scribe started by itself to render diagrams in its own process.
    if argv.first().map(String::as_str) == Some("--render-diagram") {
        return match scribe::diagram::worker::serve() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("scribe: diagram worker: {e}");
                ExitCode::from(1)
            }
        };
    }
    match run(&argv, started) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            // An exit status alone (`--health` found a failure, the editor's own status) says nothing more.
            if !failure.message.is_empty() {
                eprintln!("{}", sanitise(&failure.message));
            }
            ExitCode::from(failure.code)
        }
    }
}

fn run(argv: &[String], started: Instant) -> Result<(), Failure> {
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
        Parsed::Config => return edit_config(),
        Parsed::Health => return health(),
        Parsed::Update => return update(),
    };
    // A broken config is never ignored: scribe stops and names what is wrong in it.
    let config_path = config_path_from_env()
        .map_err(|e| Failure::new(format!("scribe: cannot find the config file: {e}"), 2))?;
    let config = load_config(&config_path).map_err(|e| Failure::new(e, 2))?;
    // A flag can only turn a preference off; the config file can turn it off for every run.
    let args = Args {
        mouse: args.mouse && config.mouse,
        watch: args.watch && config.watch,
        restore: args.restore && config.restore,
        images: args.images && config.images,
        ..args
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
            return print_piped(&doc, &args, config.max_width, &highlighter);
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
    let parsed_at = Instant::now();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let project_roots = expand_roots(&config.project_roots, home.as_deref())
        .map_err(|e| Failure::new(format!("scribe: config: {e}"), 2))?;
    let options = ViewerOptions {
        mouse: args.mouse,
        icons: config.icons,
        explorer_width: config.explorer_width,
        wrap: config.wrap,
        max_width: config.max_width,
        keys: config.keys,
        skip_folders: config.skip_folders,
        project_roots,
        home,
        restore: args.restore,
        watch: args.watch,
        images: args.images,
        cache: args.cache,
    };
    // The notice goes to stderr once the viewer is gone: with no terminal there, nobody would see it.
    let update = (config.update_check && io::stderr().is_terminal())
        .then(|| UpdateCheck::start(&state_dir()));
    let leftovers = run_viewer(start, highlighter, &options)
        .map_err(|e| Failure::new(format!("scribe: {e}"), 1))?;
    for warning in &leftovers.warnings {
        eprintln!("{}", sanitise(warning));
    }
    if args.timing {
        print_timings(started, parsed_at, &leftovers);
    }
    if let Some(update) = update {
        let config_dir = config_path.parent().unwrap_or(Path::new(""));
        match update.finish(config_dir) {
            Ok(Some(notice)) => eprintln!("{notice}"),
            Ok(None) => {}
            Err(e) => eprintln!(
                "scribe: cannot remember the check for a new version: {}",
                sanitise(&e.to_string())
            ),
        }
    }
    Ok(())
}

/// `--timing`: what the terminal answered, then when each step was reached, from the start.
fn print_timings(started: Instant, parsed_at: Instant, leftovers: &Leftovers) {
    match &leftovers.caps {
        Some(caps) => eprintln!(
            "terminal: graphics={} cell={}x{} fg={} bg={}",
            caps.graphics,
            caps.cell_w,
            caps.cell_h,
            caps.fg.as_deref().unwrap_or("none"),
            caps.bg.as_deref().unwrap_or("none")
        ),
        None => eprintln!("terminal: quit before the capability probe finished"),
    }
    let mut previous = 0.0;
    let marks = std::iter::once(("parse", parsed_at)).chain(leftovers.marks.iter().copied());
    for (label, at) in marks {
        let ms = at.duration_since(started).as_secs_f64() * 1000.0;
        eprintln!("{label:<16} {ms:>5.0} ms  (+{:.0})", ms - previous);
        previous = ms;
    }
}

/// `scribe --config`: open the config file in the editor, writing the commented defaults first
/// when there is none. The config is not loaded: a broken one can be fixed.
fn edit_config() -> Result<(), Failure> {
    let path = config_path_from_env()
        .map_err(|e| Failure::new(format!("scribe: cannot find the config file: {e}"), 1))?;
    let wrote = create_config_file(&path)
        .map_err(|e| Failure::new(format!("scribe: cannot write {}: {e}", path.display()), 1))?;
    if wrote {
        eprintln!("wrote {}", sanitise(&path.display().to_string()));
    }
    let env = |name: &str| std::env::var(name).ok();
    let editor = editor_string(env("VISUAL").as_deref(), env("EDITOR").as_deref());
    let cmd = editor_command(&editor, &path.to_string_lossy(), 1);
    let status = Command::new("sh").args(&cmd.argv).status().map_err(|e| {
        Failure::new(
            format!("scribe: could not start editor \"{}\": {e}", cmd.name),
            1,
        )
    })?;
    match status.code() {
        Some(0) => Ok(()),
        Some(127) => Err(Failure::new(
            format!(
                "scribe: editor not found: \"{}\" (set $VISUAL or $EDITOR)",
                cmd.editor
            ),
            1,
        )),
        Some(code) => Err(Failure::new("", u8::try_from(code).unwrap_or(1))),
        None => Err(Failure::new("scribe: the editor was killed", 1)),
    }
}

/// `scribe update`. The config is not loaded: a broken one does not stop an update.
fn update() -> Result<(), Failure> {
    let config_path = config_path_from_env()
        .map_err(|e| Failure::new(format!("scribe: cannot find the config folder: {e}"), 1))?;
    let config_dir = config_path.parent().unwrap_or(Path::new(""));
    let done = update_now(config_dir).map_err(|e| Failure::new(e, 1))?;
    println!("{done}");
    Ok(())
}

/// `scribe --health`: print each check, then exit 1 when scribe cannot run, else 0.
fn health() -> Result<(), Failure> {
    let facts = gather_facts().map_err(|e| Failure::new(format!("scribe: {e}"), 1))?;
    let checks = health_checks(&facts);
    println!(
        "scribe {}\n{}",
        env!("CARGO_PKG_VERSION"),
        health_report(&checks, io::stdout().is_terminal())
    );
    match health_exit_code(&checks) {
        0 => Ok(()),
        code => Err(Failure::new("", code)),
    }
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
fn piped_width(args: &Args, max_width: Option<usize>) -> usize {
    if let Some(width) = args.width {
        return width;
    }
    let available = std::env::var("COLUMNS")
        .ok()
        .and_then(|c| c.parse::<usize>().ok())
        .filter(|&c| c > 0)
        .map(|c| c.min(MAX_WIDTH))
        .unwrap_or(80);
    // The terminal's width, capped by the config's max-width; --width is taken as given.
    match max_width {
        Some(max) => available.min(max),
        None => available,
    }
}

fn print_piped(
    doc: &Doc,
    args: &Args,
    max_width: Option<usize>,
    highlighter: &Highlighter,
) -> Result<(), Failure> {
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
        ..LayoutOptions::new(piped_width(args, max_width))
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
