// The security checklist (ARCHITECTURE.md, Security checklist): what a document, a
// file name or a paste must not be able to do to the terminal, the process or the machine. Each
// test names the rule; most rules also have unit tests in their own module.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use scribe::args::{MAX_WIDTH, Parsed, parse_args};
use scribe::atomic::write_file_atomic;
use scribe::diagram::c4::parse_c4;
use scribe::diagram::cache::DiagramCache;
use scribe::diagram::fallback::diagram_listing;
use scribe::diagram::render::{Rendered, raster_width};
use scribe::diagram::service::DiagramService;
use scribe::document::{Block, parse_markdown};
use scribe::layout::{DiagramStatus, LayoutOptions, Line, layout};
use scribe::nav::links::{Target, describe_target, resolve_target};
use scribe::style::text::{render_segments, sanitise};
use scribe::term::input::{Key, KeyDecoder};
use scribe::ui::viewer::Viewer;

/// Time bounds are generous: they catch quadratic blow-ups, not slow machines.
fn ms(f: impl FnOnce()) -> u128 {
    let t = Instant::now();
    f();
    t.elapsed().as_millis()
}

fn lines(md: &str, width: usize) -> Vec<Line> {
    layout(&parse_markdown(md), &LayoutOptions::new(width))
}

fn texts(md: &str) -> Vec<String> {
    lines(md, 80)
        .iter()
        .map(|l| l.render(false).trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("scribe-security-{name}-{}", std::process::id()));
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

// ---- terminal output ----

#[test]
fn strips_bidi_overrides_and_the_kitty_placeholder_along_with_control_characters() {
    assert_eq!(sanitise("a\u{202e}b\u{2066}c\u{10eeee}d\x1be"), "abcde");
}

#[test]
fn never_shows_a_file_name_raw_in_the_status_bar() {
    let name = "x\x1b]52;c;cHduZWQ=\x07\x1b]0;PWNED\x07.md";
    let mut v = Viewer::new(
        parse_markdown("# hi"),
        "# hi".into(),
        name,
        PathBuf::from("/tmp/x.md"),
        80,
        24,
        None,
    );
    let bar = render_segments(&v.frame(Instant::now()).status, true);
    let without_sgr: String = {
        let mut out = String::new();
        let mut rest = bar.as_str();
        while let Some(i) = rest.find("\x1b[") {
            out.push_str(&rest[..i]);
            let tail = &rest[i + 2..];
            let end = tail.find('m').map(|e| e + 1).unwrap_or(tail.len());
            rest = &tail[end..];
        }
        out.push_str(rest);
        out
    };
    assert!(!without_sgr.contains('\x1b'), "{bar:?}");
    assert!(!bar.contains('\x07'));
}

#[test]
fn joins_soft_line_breaks_in_linear_time_and_keeps_the_surrounding_text() {
    assert_eq!(texts("a \n   b\tc"), ["a b c"]);
    assert_eq!(texts("  a\n b"), ["a b"]);
    let spaces = format!("a{}b", " ".repeat(200_000));
    assert!(ms(|| drop(texts(&spaces))) < 2000);
    let tabs = format!("a{}b", " \t".repeat(100_000));
    assert!(ms(|| drop(texts(&tabs))) < 2000);
}

#[test]
fn lists_a_sequence_diagram_in_linear_time_and_still_reads_every_arrow() {
    let long = format!("sequenceDiagram\na-{}!", "x".repeat(100_000));
    assert!(ms(|| drop(diagram_listing(&long))) < 1000);
    let listing =
        diagram_listing("sequenceDiagram\nA->>B: hi\nA-xB: no\nA-)B: async\nA-->>B: back").unwrap();
    let text: String = listing
        .lines
        .iter()
        .map(|l| render_segments(l, false))
        .collect::<Vec<_>>()
        .join("\n");
    for word in ["hi", "no", "async", "back"] {
        assert!(text.contains(word), "{word}: {text}");
    }
}

#[test]
fn parses_a_c4_line_in_linear_time() {
    let long = format!("C4Context\nPerson(a, \"b\"){}x", " ".repeat(40_000));
    assert!(ms(|| drop(parse_c4(&long))) < 1000);
    assert_eq!(
        parse_c4("C4Context\nPerson(a, \"b\")   {\n}")
            .elements
            .len(),
        1
    );
}

#[test]
fn sanitises_what_character_references_decode_to_in_every_parsed_field() {
    let md = [
        "![&#x202e;gnp.exe&#x10eeee;](x.png)",
        "",
        "![&#x202e;a][r]",
        "",
        "[r]: x.png",
        "",
        "```&#x202e;js&#x10eeee;\ncode\n```",
        "",
        "[a](&#x202e;http://x)",
        "",
        "a[^n]",
        "",
        "[^n]: note &#x10eeee;",
    ]
    .join("\n");
    let bidi =
        |c: char| ('\u{202a}'..='\u{202e}').contains(&c) || ('\u{2066}'..='\u{2069}').contains(&c);
    for l in lines(&md, 80) {
        let text = l.render(false);
        assert!(
            !text.chars().any(|c| bidi(c) || c == '\u{10eeee}'),
            "{text:?}"
        );
        for link in &l.links {
            assert!(!link.url.chars().any(bidi), "{:?}", link.url);
        }
    }
}

#[test]
fn parses_a_document_nested_twenty_thousand_quotes_deep() {
    let deep = format!("{} deep", ">".repeat(20_000));
    assert_eq!(parse_markdown(&deep).blocks.len(), 1);
}

/// 250 columns over 500 one-cell rows: 4 KB of source that GFM fills out with 124,500 empty cells.
fn wide_table_of_short_rows(prefix: &str) -> String {
    let header = format!("{prefix}|{}\n", "a|".repeat(250));
    let delimiter = format!("{prefix}|{}\n", "-|".repeat(250));
    let rows = format!("{prefix}|b|\n").repeat(500);
    format!("{header}{delimiter}{rows}")
}

#[test]
fn reads_tables_as_text_when_filling_them_out_would_make_too_many_empty_cells() {
    let plain = parse_markdown(&wide_table_of_short_rows(""));
    assert!(matches!(plain.blocks[0], Block::Paragraph { .. }));
    let quoted = parse_markdown(&wide_table_of_short_rows("> "));
    let Block::BlockQuote { children, .. } = &quoted.blocks[0] else {
        panic!("expected a quote")
    };
    assert!(matches!(children[0], Block::Paragraph { .. }));
    let ordinary = parse_markdown(&format!("| a | b |\n|---|---|\n{}", "| 1 |\n".repeat(500)));
    assert!(matches!(ordinary.blocks[0], Block::Table { .. }));
}

#[test]
fn caps_the_piped_width() {
    let args: Vec<String> = ["--width", "99999999", "f.md"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    match parse_args(&args) {
        Parsed::Run(a) => assert_eq!(a.width, Some(MAX_WIDTH)),
        other => panic!("{other:?}"),
    }
}

// ---- rendering ----

#[test]
fn shows_a_code_span_that_crosses_a_line_ending_as_one_span() {
    assert_eq!(texts("x `a\nb` y"), ["x a b y"]);
}

#[test]
fn keeps_tabs_and_line_endings_out_of_image_alt_text() {
    let t = texts("![a\tb\nc](x.png)");
    assert!(!t[0].contains('\t'));
    assert!(t[0].contains("a b c"), "{t:?}");
}

#[test]
fn opens_the_link_not_the_image_for_a_badge_inside_a_link() {
    let urls: std::collections::HashSet<String> =
        lines("[![CI](badge.svg)](https://ci.example/)", 80)
            .iter()
            .flat_map(|l| l.links.iter().map(|r| r.url.to_string()))
            .collect();
    assert_eq!(
        urls,
        ["https://ci.example/".to_string()].into_iter().collect()
    );
}

#[test]
fn numbers_footnotes_in_the_order_they_are_met_definitions_included() {
    let t = texts("a[^a] b[^a]\n\n[^c]: c\n[^a]: A refs [^b]\n[^b]: B");
    let notes: Vec<&String> = t
        .iter()
        .filter(|l| l.starts_with('[') && l.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
        .collect();
    let numbers: Vec<&str> = notes.iter().map(|l| &l[..3]).collect();
    assert_eq!(numbers, ["[1]", "[2]", "[3]"]);
    assert!(notes[1].contains('B'));
}

#[test]
fn restarts_tab_stops_on_every_line_of_a_raw_block() {
    let t = texts("```\na\tb\n\tc\n```");
    let (l1, l2) = (&t[1], &t[2]);
    let col = |s: &str, c: char| s.chars().position(|x| x == c).unwrap();
    assert_eq!(col(l1, 'b') - col(l1, 'a'), 4);
    assert_eq!(col(l2, 'c') - col(l1, 'a'), 4);
}

#[test]
fn lays_out_a_50_000_line_code_block_in_well_under_a_second_when_warm() {
    let doc = parse_markdown(&format!(
        "```\n{}```",
        "const x = 1; // a line of code\n".repeat(50_000)
    ));
    let opts = LayoutOptions::new(100);
    layout(&doc, &opts);
    assert!(ms(|| drop(layout(&doc, &opts))) < 3000);
}

// ---- links ----

#[test]
fn hands_the_desktop_a_canonical_url_so_a_planted_file_cannot_shadow_it() {
    let doc = Path::new("/d/x.md");
    let open = |t: &str| Target::Open(t.to_string());
    assert_eq!(
        resolve_target("https://x.command", doc),
        open("https://x.command/")
    );
    assert_eq!(
        resolve_target("https://Good.Example/a b", doc),
        open("https://good.example/a%20b")
    );
    assert_eq!(
        resolve_target("//x.example/a b", doc),
        open("https://x.example/a%20b")
    );
    for malformed in ["https://", "//"] {
        match resolve_target(malformed, doc) {
            Target::Refused { reason, .. } => assert_eq!(reason, "malformed URL"),
            other => panic!("{malformed}: {other:?}"),
        }
    }
}

#[test]
fn keeps_only_the_mail_parameters_a_client_needs() {
    let doc = Path::new("/d/x.md");
    assert_eq!(
        resolve_target(
            "mailto:a@b.c?subject=hi&attach=/etc/passwd&body=x&attachment=~/.ssh/id_rsa",
            doc
        ),
        Target::Open("mailto:a@b.c?subject=hi&body=x".into())
    );
    assert_eq!(
        resolve_target("mailto:a@b.c", doc),
        Target::Open("mailto:a@b.c".into())
    );
    assert_eq!(describe_target("mailto:a%40b.c"), "mail to a@b.c");
}

#[test]
fn names_the_real_host_first_when_saying_what_it_opens() {
    let tricky = format!(
        "https://accounts.google.com:{}@evil.example/signin",
        "x".repeat(200)
    );
    assert!(describe_target(&tricky).starts_with("evil.example ("));
    assert_eq!(describe_target("mailto:a@b.c?subject=x"), "mail to a@b.c");
    assert_eq!(describe_target("/real/path.pdf"), "/real/path.pdf");
}

// ---- files ----

#[test]
fn writes_private_files_atomically_with_nothing_left_behind() {
    let dir = temp_dir("atomic");
    let path = dir.join("f");
    write_file_atomic(&path, b"one").unwrap();
    write_file_atomic(&path, b"two").unwrap();
    assert_eq!(names(&dir), ["f"]);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn png(bytes: usize) -> Vec<u8> {
    let mut png = vec![0u8; bytes];
    png[..4].copy_from_slice(&[0x89, b'P', b'N', b'G']);
    png
}

#[test]
fn reads_an_oversized_cached_image_as_a_miss() {
    let dir = temp_dir("cache-big");
    std::fs::write(dir.join("k.png"), png(8_000_001)).unwrap();
    std::fs::write(
        dir.join("k.json"),
        r#"{"cols":1,"rows":1,"width":1,"height":1}"#,
    )
    .unwrap();
    assert!(DiagramCache::new(dir.clone(), true).get("k").is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn keeps_the_disk_cache_bounded_and_clears_leftovers() {
    let dir = temp_dir("cache-bounded");
    let entry = Rendered {
        png: png(1024),
        cols: 1,
        rows: 1,
        width: 1,
        height: 1,
    };
    let mut cache = DiagramCache::new(dir.clone(), true);
    for i in 0..260 {
        cache.set(&format!("k{i}"), &entry).unwrap();
    }
    let count = |ext: &str| names(&dir).iter().filter(|n| n.ends_with(ext)).count();
    assert_eq!(count(".png"), 256);
    assert_eq!(count(".json"), 256);
    assert!(DiagramCache::new(dir.clone(), true).get("k259").is_some());
    // A temporary file from a killed process, and a .json without its image.
    let tmp = dir.join("x.png.abc.tmp");
    std::fs::write(&tmp, "half").unwrap();
    let old = SystemTime::now() - Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(&tmp)
        .unwrap()
        .set_modified(old)
        .unwrap();
    std::fs::write(dir.join("orphan.json"), "{}").unwrap();
    cache.set("another", &entry).unwrap();
    let left = names(&dir);
    assert!(!left.contains(&"x.png.abc.tmp".to_string()));
    assert!(!left.contains(&"orphan.json".to_string()));
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---- input ----

fn kinds(keys: &[Key]) -> Vec<String> {
    keys.iter()
        .map(|k| match k {
            Key::Paste(text) => format!("paste:{}", text.chars().count()),
            Key::Key { name, .. } => name.clone(),
            Key::Reply(_) => "reply".into(),
            _ => "mouse".into(),
        })
        .collect()
}

#[test]
fn never_types_the_tail_of_an_oversized_paste_as_keys() {
    let mut d = KeyDecoder::default();
    let paste = format!("\x1b[200~{}", "x".repeat(70_000));
    assert_eq!(kinds(&d.feed(&paste, 0)), ["paste:65536"]);
    assert!(kinds(&d.feed("qe:!\x1b[20", 0)).is_empty());
    assert_eq!(kinds(&d.feed("1~j", 0)), ["j"]);
    assert_eq!(d.next_expiry(0), None);
}

#[test]
fn delivers_a_paste_that_stalled_and_still_discards_the_rest_of_it() {
    let mut d = KeyDecoder::default();
    assert!(d.feed("\x1b[200~hello ", 0).is_empty());
    // A paste in progress is given longer than a key sequence.
    assert!(d.expire(600).is_empty());
    assert_eq!(kinds(&d.expire(2100)), ["paste:6"]);
    assert!(d.feed("qef\x1b[201~", 2200).is_empty());
    assert_eq!(kinds(&d.feed("j", 2300)), ["j"]);
}

#[test]
fn a_ctrl_c_ends_discard_mode_so_keys_are_never_swallowed_for_good() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b[200~{}", "x".repeat(70_000)), 0);
    assert!(d.feed("abc", 100).is_empty());
    assert_eq!(d.next_expiry(100), None);
    assert!(d.expire(60_000).is_empty());
    assert!(d.feed("\x03", 60_100).is_empty());
    assert_eq!(kinds(&d.feed("j", 60_200)), ["j"]);
}

#[test]
fn never_types_the_tail_of_a_paste_that_stalled_twice() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b[200~{}", "x".repeat(70_000)), 0);
    // A long pause, then the tail of the paste arrives in pieces, ending in its end marker.
    assert!(d.expire(5000).is_empty());
    assert!(d.feed("q!rm -r", 5100).is_empty());
    assert!(d.feed("f x\r\x1b[201~", 5200).is_empty());
    assert_eq!(kinds(&d.feed("j", 5300)), ["j"]);
}

#[test]
fn a_partial_end_marker_held_while_discarding_is_not_escape() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b[200~{}\x1b", "x".repeat(70_000)), 0);
    assert!(d.expire(100).is_empty());
    assert!(d.feed("[201~", 150).is_empty());
    assert_eq!(kinds(&d.feed("j", 200)), ["j"]);
}

#[test]
fn caps_a_paste_whose_end_marker_has_arrived() {
    let mut d = KeyDecoder::default();
    assert!(
        d.feed(&format!("\x1b[200~{}", "x".repeat(60_000)), 0)
            .is_empty()
    );
    let keys = d.feed(&format!("{}\x1b[201~", "x".repeat(60_000)), 10);
    assert_eq!(kinds(&keys), ["paste:65536"]);
}

#[test]
fn hands_the_terminal_to_an_editor_with_discard_mode_off() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b[200~{}", "x".repeat(70_000)), 0);
    d.flush();
    assert_eq!(kinds(&d.feed("j", 0)), ["j"]);
}

#[test]
fn does_not_count_a_split_end_marker_as_paste_text() {
    let mut d = KeyDecoder::default();
    assert!(
        d.feed(&format!("\x1b[200~{}\x1b[201", "x".repeat(65_533)), 0)
            .is_empty()
    );
    assert_eq!(kinds(&d.feed("~", 0)), ["paste:65533"]);
}

#[test]
fn drops_a_runaway_control_sequence_instead_of_holding_it_forever() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b[{}", "1;".repeat(3000)), 0);
    assert_eq!(d.next_expiry(0), None);
    // Its rest is skipped up to its final byte, never typed.
    assert!(d.feed("2;3", 10).is_empty());
    assert_eq!(kinds(&d.feed("Rj", 20)), ["j"]);
}

#[test]
fn never_types_the_rest_of_a_runaway_terminal_string() {
    let mut d = KeyDecoder::default();
    d.feed(&format!("\x1b]11;{}", "x".repeat(5000)), 0);
    assert!(d.feed("!rm -rf x\r", 10).is_empty());
    assert_eq!(kinds(&d.feed("\x1b\\j", 20)), ["j"]);
}

#[test]
fn never_types_the_rest_of_a_reply_whose_wait_ran_out() {
    let mut d = KeyDecoder::default();
    assert!(d.feed("\x1b]11;rgb:1e", 0).is_empty());
    // The main thread was busy: the wait ran out before the rest was read.
    assert!(d.expire(600).is_empty());
    assert!(d.feed("1e/1e1e/2e2e\x07", 700).is_empty());
    assert_eq!(kinds(&d.feed("j", 800)), ["j"]);
}

// ---- diagram rendering ----

#[test]
fn refuses_a_fence_over_50_000_characters_without_queueing_it() {
    let service = DiagramService::new(
        8,
        16,
        "#000000".into(),
        "#ffffff".into(),
        DiagramCache::new(PathBuf::from("/nonexistent"), false),
        |_| true,
    );
    let source = format!("graph LR\n{}", "a-->b\n".repeat(10_000));
    match service.status(&source, 80) {
        DiagramStatus::Failed(error) => assert!(error.contains("50000 characters"), "{error}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn lists_no_fence_over_50_000_characters() {
    // A flowchart or state diagram costs time quadratic in its size to list, at every layout.
    let long = format!("stateDiagram-v2\n{}", "a --> b\n".repeat(7_000));
    assert!(long.chars().count() > 50_000);
    assert!(diagram_listing(&long).is_none());
    assert!(diagram_listing("stateDiagram-v2\na --> b").is_some());
    let flowchart = format!("flowchart TD\n{}", "a --> b\n".repeat(7_000));
    assert!(diagram_listing(&flowchart).is_none());
}

#[test]
fn lists_a_c4_or_sequence_diagram_past_50_000_characters_in_linear_time() {
    // Their listings are linear, so a long one is still listed rather than shown as source.
    let c4 = format!(
        "C4Context\n{}",
        (0..20_000)
            .map(|i| format!("System(s{i}, \"System {i}\")\n"))
            .collect::<String>()
    );
    assert!(c4.chars().count() > 200_000);
    let sequence = format!("sequenceDiagram\n{}", "A->>B: hi\n".repeat(20_000));
    let mut listed = (false, false);
    let took = ms(|| {
        listed = (
            diagram_listing(&c4).is_some(),
            diagram_listing(&sequence).is_some(),
        )
    });
    assert_eq!(listed, (true, true));
    assert!(took < 2000, "{took} ms");
}

#[test]
fn keeps_a_tall_thin_drawing_inside_the_pixel_budget() {
    let w = raster_width(36.0, 36.0, 1_260_000.0);
    assert!(w * (w * 1_260_000.0 / 36.0) <= 16_000_001.0);
    assert_eq!(raster_width(800.0, 800.0, 600.0), 1600.0);
}

// ---- git output from a hostile repository ----

#[test]
fn paths_git_prints_never_leave_the_browsed_folder() {
    use scribe::explorer::files::is_inside;
    use scribe::explorer::grep::parse_grep_counts;
    use scribe::explorer::status::parse_status;
    for bad in ["../../.ssh/config", "/etc/hosts", "a/../../b", "./x", ""] {
        assert!(!is_inside(bad), "{bad}");
    }
    assert!(is_inside("docs/a.md"));
    let entries = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(parse_status(&entries(&["?? ../../.ssh/config", " M /etc/hosts"]), "").is_empty());
    let hits = parse_grep_counts(&entries(&["../x.md", "1\nok.md", "2\n"]));
    let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths, ["ok.md"]);
}

// ---- the diagram cache ----

#[test]
fn reads_neither_a_fifo_nor_a_symlink_from_the_cache() {
    let dir = temp_dir("cache-planted");
    std::fs::write(
        dir.join("k.json"),
        r#"{"cols":1,"rows":1,"width":1,"height":1}"#,
    )
    .unwrap();
    let fifo = std::ffi::CString::new(dir.join("k.png").to_str().unwrap()).unwrap();
    // SAFETY: a valid path; mkfifo only creates the node.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let started = Instant::now();
    assert!(DiagramCache::new(dir.clone(), true).get("k").is_none());
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "blocked on the FIFO"
    );
    std::fs::remove_file(dir.join("k.png")).unwrap();
    let real = dir.join("real.png");
    std::fs::write(&real, png(16)).unwrap();
    std::os::unix::fs::symlink(&real, dir.join("k.png")).unwrap();
    assert!(DiagramCache::new(dir.clone(), true).get("k").is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn does_not_use_a_cache_folder_others_can_write_to() {
    let dir = temp_dir("cache-shared");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
    let entry = Rendered {
        png: png(16),
        cols: 1,
        rows: 1,
        width: 1,
        height: 1,
    };
    DiagramCache::new(dir.clone(), true)
        .set("k", &entry)
        .unwrap();
    assert!(names(&dir).is_empty(), "wrote into a shared folder");
    std::fs::remove_dir_all(&dir).unwrap();
}

// ---- the `!` command ----

#[test]
fn the_output_panel_title_is_one_line() {
    let title = scribe::nav::command::output_title("ls\tx\ny", "cannot follow\nthe cd");
    assert!(!title.contains(['\t', '\n', '\r']), "{title:?}");
}
