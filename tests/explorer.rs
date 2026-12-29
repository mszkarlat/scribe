// The explorer without the viewer: the file tree, the pane's keys and rows, what git ignores,
// and the file list for `p`.
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use scribe::explorer::files::{
    FILE_LIMIT, FileScope, ListError, git_files, ignored_paths, index_size, list_files, walk_files,
};
use scribe::explorer::finder::{FinderKind, Listed};
use scribe::explorer::pane::{Explorer, ExplorerAction, Fetched, fit_name, guides};
use scribe::explorer::tree::{DirEntryInfo, DiskFs, FileTree, RowKind, TreeFs};
use scribe::style::text::{Segment, Style, seg, text_width};

/// A fresh folder laid out as the TS tests lay it out.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "scribe-explorer-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("docs/deep")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("docs/guide.md"), "# Guide\n").unwrap();
        std::fs::write(root.join("docs/deep/x.sh"), "echo hi\n").unwrap();
        std::fs::write(root.join("file10.md"), "").unwrap();
        std::fs::write(root.join("file2.md"), "").unwrap();
        std::fs::write(root.join("README.md"), "# Read me\n").unwrap();
        std::fs::write(root.join(".env"), "A=1\n").unwrap();
        Fixture { root }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// A git repo here, the fake `.git` folder replaced by a real one.
    fn git_init(&self) {
        std::fs::remove_dir_all(self.root.join(".git")).unwrap();
        git(&self.root, &["init", "-q"]);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // A test that failed half way still cleans up; a failure here hides nothing it tests.
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn names(tree: &mut FileTree) -> Vec<String> {
    tree.rows()
        .iter()
        .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
        .collect()
}

fn text(row: &[Segment]) -> String {
    row.iter().map(|s| s.text.as_str()).collect()
}

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

// ---- the file tree ----

#[test]
fn lists_everything_folders_first_names_in_natural_order() {
    let f = Fixture::new("order");
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    assert_eq!(
        names(&mut t),
        [".git", "docs", ".env", "file2.md", "file10.md", "README.md"]
    );
}

#[test]
fn reads_a_folder_only_when_opened_and_nests_its_entries() {
    let f = Fixture::new("nest");
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    t.expand(&f.path("docs"));
    assert_eq!(
        names(&mut t),
        [
            ".git",
            "docs",
            "  deep",
            "  guide.md",
            ".env",
            "file2.md",
            "file10.md",
            "README.md"
        ]
    );
    t.reveal(&f.path("docs/deep/x.sh"));
    assert!(names(&mut t).contains(&"    x.sh".to_string()));
    t.collapse(&f.path("docs"));
    assert!(!names(&mut t).contains(&"  deep".to_string()));
}

#[test]
fn a_chain_of_single_folders_is_one_row_standing_for_the_last() {
    let f = Fixture::new("chain");
    std::fs::create_dir_all(f.path("src/a/b")).unwrap();
    std::fs::write(f.path("src/a/b/f.ts"), "").unwrap();
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    let chain = t
        .rows()
        .iter()
        .find(|r| r.name == "src/a/b")
        .cloned()
        .unwrap();
    assert_eq!(
        (chain.path.clone(), chain.kind, chain.depth, chain.open),
        (f.path("src/a/b"), RowKind::Dir, 0, false)
    );
    t.expand(&chain.path);
    assert!(names(&mut t).contains(&"  f.ts".to_string()));
    // A folder holding a file besides its folder is not chained.
    std::fs::write(f.path("src/a/g.ts"), "").unwrap();
    t.refresh();
    assert!(names(&mut t).contains(&"src/a".to_string()));
}

/// A filesystem whose every folder holds one folder named `x`, for ever.
struct Endless;

impl TreeFs for Endless {
    fn read_dir(&self, _: &Path) -> io::Result<Vec<DirEntryInfo>> {
        Ok(vec![DirEntryInfo {
            name: "x".into(),
            is_dir: true,
            is_symlink: false,
        }])
    }
    fn is_dir(&self, _: &Path) -> io::Result<bool> {
        Ok(true)
    }
}

#[test]
fn a_chain_that_never_ends_stops_after_64_hops() {
    let mut t = FileTree::new(PathBuf::from("/r"), Box::new(Endless));
    assert_eq!(t.rows()[0].name.split('/').count(), 65);
}

#[test]
fn a_symlinked_folder_is_a_folder_a_broken_link_a_file() {
    let f = Fixture::new("links");
    std::os::unix::fs::symlink(f.path("docs"), f.path("linked")).unwrap();
    std::os::unix::fs::symlink(f.path("missing"), f.path("broken")).unwrap();
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    let kind =
        |t: &mut FileTree, name: &str| t.rows().iter().find(|r| r.name == name).map(|r| r.kind);
    assert_eq!(kind(&mut t, "linked"), Some(RowKind::Dir));
    assert_eq!(kind(&mut t, "broken"), Some(RowKind::File));
}

/// A filesystem with one folder, `docs`, that cannot be read.
struct Locked;

impl TreeFs for Locked {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        if path.ends_with("docs") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(vec![DirEntryInfo {
            name: "docs".into(),
            is_dir: true,
            is_symlink: false,
        }])
    }
    fn is_dir(&self, _: &Path) -> io::Result<bool> {
        Ok(true)
    }
}

#[test]
fn an_unreadable_folder_shows_a_row_under_it() {
    let mut t = FileTree::new(PathBuf::from("/r"), Box::new(Locked));
    t.expand(Path::new("/r/docs"));
    let rows: Vec<(RowKind, String, usize)> = t
        .rows()
        .iter()
        .map(|r| (r.kind, r.name.clone(), r.depth))
        .collect();
    assert_eq!(
        rows,
        [
            (RowKind::Dir, "docs".into(), 0),
            (RowKind::Error, "(permission denied)".into(), 1)
        ]
    );
}

#[test]
fn picks_up_new_files_on_refresh() {
    let f = Fixture::new("refresh");
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    t.rows();
    std::fs::write(f.path("new.md"), "").unwrap();
    assert!(!names(&mut t).contains(&"new.md".to_string()));
    t.refresh();
    assert!(names(&mut t).contains(&"new.md".to_string()));
}

#[test]
fn opening_a_folder_reads_it_again() {
    let f = Fixture::new("reopen");
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    t.expand(&f.path("docs"));
    t.rows();
    t.collapse(&f.path("docs"));
    std::fs::remove_file(f.path("docs/guide.md")).unwrap();
    t.expand(&f.path("docs"));
    assert!(!names(&mut t).contains(&"  guide.md".to_string()));
}

#[test]
fn show_only_lists_the_given_files_and_their_folders_open() {
    let f = Fixture::new("only");
    let mut t = FileTree::new(f.root.clone(), Box::new(DiskFs));
    t.show_only(Some(&[
        "docs/deep/gone.md".to_string(),
        "README.md".to_string(),
    ]));
    assert_eq!(names(&mut t), ["docs/deep", "  gone.md", "README.md"]);
    // A folder closed meanwhile stays closed when listed again.
    t.collapse(&f.path("docs"));
    t.show_only(Some(&[
        "docs/a.md".to_string(),
        "docs/deep/gone.md".to_string(),
    ]));
    assert_eq!(names(&mut t), ["docs"]);
    // `{` / `}` go through every listed file in the tree's order, closed folders included.
    assert_eq!(
        t.listed_files(),
        [f.path("docs/deep/gone.md"), f.path("docs/a.md")]
    );
    t.show_only(None);
    assert!(names(&mut t).contains(&"file2.md".to_string()));
    assert!(t.listed_files().is_empty());
}

// ---- the pane ----

#[test]
fn cuts_a_long_name_in_the_middle_keeping_its_extension() {
    let plain = |segs: Vec<Segment>| text(&segs);
    let p = Style::PLAIN;
    assert_eq!(
        plain(fit_name(&[seg("short.ts", &p)], 20, 3, &p)),
        "short.ts"
    );
    assert_eq!(
        plain(fit_name(
            &[seg("a-very-long-component-name.tsx", &p)],
            16,
            4,
            &p
        )),
        "a-very-lo…me.tsx"
    );
    assert_eq!(plain(fit_name(&[seg("abcdefgh", &p)], 4, 0, &p)), "abc…");
}

#[test]
fn draws_tree_lines_like_neovim() {
    // docs/            ├╴
    //   deep/          │ ├╴
    //     x.sh         │ │ └╴   the last in deep/, under a folder with more after it
    //   guide.md       │ └╴
    // file.md          └╴
    let lines = guides(&[0, 1, 2, 1, 0]);
    assert_eq!(lines, ["├╴", "│ ├╴", "│ │ └╴", "│ └╴", "└╴"]);
    // The next sibling counts when it is out of view: the rows are passed whole.
    let lines = guides(&[0, 1, 1, 1, 1, 0]);
    assert_eq!(lines[1], "│ ├╴");
}

#[test]
fn goes_up_from_a_file_to_the_chain_row_it_is_under() {
    let f = Fixture::new("up");
    std::fs::create_dir_all(f.path("src/a")).unwrap();
    std::fs::write(f.path("src/a/f.ts"), "").unwrap();
    let mut e = Explorer::new(f.root.clone(), false);
    e.select(&f.path("src/a/f.ts"), None);
    e.key("left", 20);
    assert_eq!(e.current().map(|r| r.name), Some("src/a".to_string()));
}

#[test]
fn opens_a_folder_at_its_readme_else_its_first_file() {
    let f = Fixture::new("initial");
    assert_eq!(
        Explorer::new(f.root.clone(), false).initial_file(),
        Some(f.path("README.md"))
    );
    std::fs::remove_file(f.path("README.md")).unwrap();
    assert_eq!(
        Explorer::new(f.root.clone(), false).initial_file(),
        Some(f.path("file2.md"))
    );
    std::fs::remove_file(f.path("file2.md")).unwrap();
    std::fs::remove_file(f.path("file10.md")).unwrap();
    assert_eq!(
        Explorer::new(f.root.clone(), false).initial_file(),
        Some(f.path(".env"))
    );
}

#[test]
fn previews_as_the_cursor_moves_opens_with_right_goes_up_with_left() {
    let f = Fixture::new("keys");
    let mut e = Explorer::new(f.root.clone(), false);
    let none = Some(ExplorerAction::default());
    assert_eq!(e.key("j", 20), none);
    assert_eq!(e.key("right", 20), none);
    assert_eq!(e.key("right", 20), none);
    assert_eq!(
        e.key("j", 20),
        Some(ExplorerAction {
            preview: Some(f.path("docs/guide.md")),
            ..ExplorerAction::default()
        })
    );
    assert_eq!(
        e.key("right", 20),
        Some(ExplorerAction {
            focus_viewer: true,
            ..ExplorerAction::default()
        })
    );
    assert_eq!(e.key("left", 20), none);
    assert_eq!(e.current().map(|r| r.name), Some("docs".to_string()));
    e.key("left", 20);
    assert!(!e.rows().iter().any(|r| r.name == "guide.md"));
    for not_ours in ["q", "h", "l"] {
        assert_eq!(e.key(not_ours, 20), None, "{not_ours} is the viewer's");
    }
}

#[test]
fn space_acts_as_enter() {
    let f = Fixture::new("space");
    let mut e = Explorer::new(f.root.clone(), false);
    e.select(&f.path("docs"), None);
    e.key(" ", 20);
    assert!(e.rows().iter().any(|r| r.name == "guide.md"));
    assert_eq!(e.current().map(|r| r.name), Some("docs".to_string()));
    e.key(" ", 20);
    assert!(!e.rows().iter().any(|r| r.name == "guide.md"));
    e.select(&f.path("docs/guide.md"), None);
    assert_eq!(
        e.key(" ", 20),
        Some(ExplorerAction {
            focus_viewer: true,
            ..ExplorerAction::default()
        })
    );
}

#[test]
fn keeps_the_cursor_on_screen_and_draws_exactly_the_width() {
    let f = Fixture::new("width");
    for i in 0..30 {
        std::fs::write(f.path(&format!("f{i:02}-{}.md", "long".repeat(5))), "").unwrap();
    }
    let mut e = Explorer::new(f.root.clone(), false);
    e.key("G", 10);
    let rows = e.render(16, 10, true, None, None);
    assert_eq!(rows.len(), 10);
    for r in &rows {
        assert_eq!(text_width(&text(r)), 16, "{:?}", text(r));
    }
    assert!(text(&rows[9]).contains("README"));
}

#[test]
fn never_draws_a_control_character_line_break_or_tab_from_a_name() {
    let f = Fixture::new("controls");
    std::fs::write(f.path("evil\x1b]0;x\x07.md"), "").unwrap();
    std::fs::write(f.path("two\nlines\tand tab.md"), "").unwrap();
    let rows: Vec<String> = Explorer::new(f.root.clone(), false)
        .render(40, 12, false, None, None)
        .iter()
        .map(|r| text(r))
        .collect();
    let all = rows.concat();
    assert!(
        !all.contains('\x1b')
            && !all.contains('\x07')
            && !all.contains('\n')
            && !all.contains('\t')
    );
    assert!(
        rows.iter()
            .find(|r| r.contains("two"))
            .unwrap()
            .contains("two?lines?and tab.md")
    );
}

#[test]
fn draws_a_coloured_icon_only_with_icons_on() {
    let f = Fixture::new("icons");
    std::fs::write(f.path("constructor"), "").unwrap();
    let mut e = Explorer::new(f.root.clone(), true);
    let rows = e.render(30, 10, false, None, None);
    for r in &rows {
        assert_eq!(text_width(&text(r)), 30);
    }
    let find = |needle: &str| {
        rows.iter()
            .map(|r| text(r))
            .find(|r| r.contains(needle))
            .unwrap()
    };
    assert!(find("README.md").contains("\u{e609} README.md"));
    assert!(find(".git").contains("▸ \u{e5fb} .git"));
    assert!(find("docs").contains("▸ \u{e5ff} docs"));
    assert!(find("constructor").contains("\u{f0214} constructor"));
    // The icon is coloured, the name in the row's own style.
    let icon = rows
        .iter()
        .flatten()
        .find(|s| s.text == "\u{e609} ")
        .unwrap();
    assert_eq!(icon.style.fg, Some(15));
    let plain = Explorer::new(f.root.clone(), false).render(30, 10, false, None, None);
    assert!(!plain.iter().any(|r| text(r).contains('\u{e609}')));
}

#[test]
fn keys_act_on_the_cursor_in_view_after_the_wheel_scrolled_it_away() {
    let f = Fixture::new("wheel");
    for i in 0..30 {
        std::fs::create_dir(f.path(&format!("d{i:02}"))).unwrap();
    }
    let mut e = Explorer::new(f.root.clone(), false);
    e.wheel(20, 10);
    e.key("right", 10);
    assert!(text(&e.render(30, 10, true, None, None)[1]).contains(".git"));
}

#[test]
fn after_a_refresh_a_cursor_whose_folder_is_gone_moves_to_the_nearest_folder() {
    let f = Fixture::new("gone");
    std::fs::create_dir(f.path("docs/deep/gone")).unwrap();
    std::fs::write(f.path("docs/deep/gone/f.md"), "").unwrap();
    let mut e = Explorer::new(f.root.clone(), false);
    e.select(&f.path("docs/deep/gone/f.md"), None);
    std::fs::remove_dir_all(f.path("docs/deep/gone")).unwrap();
    e.refresh(20);
    assert_eq!(e.current().map(|r| r.path), Some(f.path("docs/deep")));
}

#[test]
fn forgets_a_deleted_folder_on_refresh() {
    let f = Fixture::new("forget");
    let mut e = Explorer::new(f.root.clone(), false);
    e.select(&f.path("docs/deep/x.sh"), None);
    std::fs::remove_dir_all(f.path("docs")).unwrap();
    e.refresh(20);
    std::fs::create_dir_all(f.path("docs/deep")).unwrap();
    e.refresh(20);
    assert!(!e.tree().is_open(&f.path("docs")));
}

#[test]
fn a_refresh_never_stops_a_file_listing_and_a_stale_list_is_listed_again() {
    let f = Fixture::new("relist");
    let mut e = Explorer::new(f.root.clone(), false);
    let running = e.request_files(FileScope::Usual).expect("a first listing");
    // Each scope has its own listing: asking for all files does not stop the usual ones.
    let all = e
        .request_files(FileScope::All)
        .expect("a listing of all files");
    // The folders change on disk while it runs: the listing keeps going.
    e.refresh(20);
    assert!(!running.cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!all.cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        e.request_files(FileScope::Usual).is_none(),
        "one listing at a time"
    );
    let listed = list_files(
        &f.root,
        FileScope::Usual,
        &[],
        &no_cancel(),
        FILE_LIMIT,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(
        e.take_files(
            FileScope::Usual,
            &running,
            Ok(Listed::new(listed, FinderKind::File))
        ),
        Ok(Fetched::Shown)
    );
    assert!(
        e.files(FileScope::Usual).is_some(),
        "the stale list is kept"
    );
    assert!(e.files_stale(FileScope::Usual));
    let again = e
        .request_files(FileScope::Usual)
        .expect("a stale list is listed again");
    assert!(!e.files_stale(FileScope::Usual));
    let listed = list_files(
        &f.root,
        FileScope::Usual,
        &[],
        &no_cancel(),
        FILE_LIMIT,
        &mut |_, _| {},
    )
    .unwrap();
    e.take_files(
        FileScope::Usual,
        &again,
        Ok(Listed::new(listed, FinderKind::File)),
    )
    .unwrap();
    assert!(
        e.request_files(FileScope::Usual).is_none(),
        "a current list is not listed again"
    );
}

#[test]
fn a_refresh_with_nothing_listed_leaves_nothing_stale() {
    let f = Fixture::new("relist-none");
    let mut e = Explorer::new(f.root.clone(), false);
    e.refresh(20);
    assert!(!e.files_stale(FileScope::Usual));
    assert!(e.request_files(FileScope::Usual).is_some());
}

#[test]
fn re_rooting_browses_the_new_folder_from_the_top() {
    let f = Fixture::new("reroot");
    let mut e = Explorer::new(f.root.clone(), false);
    e.tree_mut().expand(&f.path("docs"));
    e.set_root(f.path("docs"));
    assert_eq!(e.root(), f.path("docs"));
    let rows: Vec<String> = e.rows().iter().map(|r| r.name.clone()).collect();
    assert_eq!(rows, ["deep", "guide.md"]);
    assert_eq!(e.current().map(|r| r.name), Some("deep".to_string()));
}

// ---- what git ignores ----

#[test]
fn greys_what_git_ignores_and_everything_under_an_ignored_folder() {
    let f = Fixture::new("ignored");
    f.git_init();
    std::fs::write(f.path(".gitignore"), "node_modules/\n*.log\n").unwrap();
    std::fs::create_dir_all(f.path("node_modules/pkg")).unwrap();
    std::fs::write(f.path("node_modules/pkg/a.js"), "").unwrap();
    std::fs::write(f.path("docs/deep/x.log"), "").unwrap();
    let mut e = Explorer::new(f.root.clone(), false);
    let ticket = e.request_ignored().expect("a lookup");
    let found = ignored_paths(e.root(), &ticket.cancel).map_err(|e| e.to_string());
    assert_eq!(e.take_ignored(&ticket, found), Ok(true));
    assert!(e.is_ignored(&f.path("node_modules")));
    assert!(e.is_ignored(&f.path("node_modules/pkg/a.js")));
    assert!(e.is_ignored(&f.path("docs/deep/x.log")));
    assert!(!e.is_ignored(&f.path("docs")));
    assert!(!e.is_ignored(&f.path("README.md")));
    let rows = e.render(40, 12, false, None, None);
    let row = rows
        .iter()
        .find(|r| text(r).contains("node_modules"))
        .unwrap();
    assert!(
        row.iter()
            .any(|s| s.text.contains("node_modules") && s.style.dim && s.style.fg == Some(12))
    );
}

#[test]
fn the_git_index_is_found_from_any_folder_of_the_work_tree_without_git() {
    let f = Fixture::new("index-size");
    f.git_init();
    assert_eq!(
        index_size(&f.root).unwrap(),
        0,
        "nothing staged yet: no index"
    );
    git(&f.root, &["add", "."]);
    let size = std::fs::metadata(f.path(".git/index")).unwrap().len();
    assert!(size > 0);
    assert_eq!(index_size(&f.root).unwrap(), size);
    assert_eq!(index_size(&f.path("docs/deep")).unwrap(), size);
    // A linked worktree or submodule: `.git` is a file naming the real folder, here relative.
    let linked = f.path("docs/linked");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join(".git"), "gitdir: ../../.git\n").unwrap();
    assert_eq!(index_size(&linked).unwrap(), size);
    std::fs::write(linked.join(".git"), "not a pointer\n").unwrap();
    assert!(
        index_size(&linked).is_err(),
        "a .git file naming nothing is an error"
    );
}

/// `index_size` on a thread: a `.git` it blocks on fails the test instead of hanging the suite.
fn index_size_within_a_second(root: PathBuf) -> io::Result<u64> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = send.send(index_size(&root));
    });
    receive
        .recv_timeout(Duration::from_secs(1))
        .expect("index_size blocked on the .git")
}

#[test]
fn a_git_entry_that_is_no_file_is_passed_over_and_a_huge_one_never_read() {
    let f = Fixture::new("index-size-hostile");
    f.git_init();
    git(&f.root, &["add", "."]);
    let size = std::fs::metadata(f.path(".git/index")).unwrap().len();
    // As git does, a `.git` that is neither a folder nor a regular file is passed over for the
    // repository above, never opened: a FIFO would block, `/dev/zero` read without end.
    let fifo = f.path("docs/fifo");
    std::fs::create_dir(&fifo).unwrap();
    let node = std::ffi::CString::new(fifo.join(".git").to_str().unwrap()).unwrap();
    // SAFETY: a valid path; mkfifo only creates the node.
    assert_eq!(unsafe { libc::mkfifo(node.as_ptr(), 0o600) }, 0);
    assert_eq!(index_size_within_a_second(fifo).unwrap(), size);
    let zero = f.path("docs/zero");
    std::fs::create_dir(&zero).unwrap();
    std::os::unix::fs::symlink("/dev/zero", zero.join(".git")).unwrap();
    assert_eq!(index_size_within_a_second(zero).unwrap(), size);
    // A `.git` file past git's 1 MB limit is an error, as git's "too large to be a .git file".
    let huge = f.path("docs/huge");
    std::fs::create_dir(&huge).unwrap();
    let mut text = String::from("gitdir: ../../.git\n");
    text.push_str(&"x".repeat(1024 * 1024));
    std::fs::write(huge.join(".git"), text).unwrap();
    assert!(
        index_size(&huge).is_err(),
        "a .git file over 1 MB is not read"
    );
}

#[test]
fn a_folder_is_prefetched_once_and_again_after_another_is_browsed() {
    let f = Fixture::new("prefetch-once");
    f.git_init();
    std::fs::write(f.path(".gitignore"), "docs/\n").unwrap();
    let mut e = Explorer::new(f.path("docs"), false);
    let look_up = |e: &mut Explorer| {
        let ticket = e.request_ignored().expect("a lookup");
        let found = ignored_paths(e.root(), &ticket.cancel).map_err(|e| e.to_string());
        assert_eq!(e.take_ignored(&ticket, found), Ok(true));
    };
    look_up(&mut e);
    // A folder git ignores is in a work tree, but git lists none of its files.
    let ticket = e.request_prefetch().expect("a work tree is prefetched");
    let listed = git_files(e.root(), 1000, &ticket.cancel).unwrap();
    assert!(listed.is_none_or(|l| l.paths.is_empty()));
    assert!(e.release_files(FileScope::Usual, &ticket));
    look_up(&mut e);
    assert!(e.request_prefetch().is_none(), "once per folder");
    e.set_root(f.root.clone());
    look_up(&mut e);
    assert!(e.request_prefetch().is_some(), "another folder: prefetched");
}

#[test]
fn greys_everything_when_the_browsed_folder_is_itself_ignored() {
    let f = Fixture::new("self-ignored");
    f.git_init();
    std::fs::write(f.path(".gitignore"), "docs/\n").unwrap();
    for at in [f.path("docs"), f.path("docs/deep")] {
        let mut e = Explorer::new(at, false);
        let ticket = e.request_ignored().expect("a lookup");
        let found = ignored_paths(e.root(), &ticket.cancel).map_err(|e| e.to_string());
        assert_eq!(e.take_ignored(&ticket, found), Ok(true));
        let paths: Vec<PathBuf> = e.rows().iter().map(|r| r.path.clone()).collect();
        assert!(paths.iter().all(|p| e.is_ignored(p)));
    }
}

#[test]
fn a_lookup_asked_for_while_one_runs_runs_once_after_it() {
    let f = Fixture::new("superseded");
    let mut e = Explorer::new(f.root.clone(), false);
    let first = e.request_ignored().expect("a first lookup");
    // Asked again while it runs (the folder changed): it is not stopped, and runs once more after.
    assert!(e.request_ignored().is_none());
    assert!(e.request_ignored().is_none());
    assert!(!first.cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(e.take_ignored(&first, Ok(None)), Ok(true));
    assert!(e.take_ignored_again(), "asked for again once");
    assert!(!e.take_ignored_again());
    let second = e.request_ignored().expect("the lookup after");
    e.set_root(f.root.clone());
    assert!(second.cancel.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        e.take_ignored(&second, Ok(None)),
        Ok(false),
        "another folder: dropped"
    );
}

#[test]
fn greys_nothing_outside_a_git_work_tree() {
    let f = Fixture::new("not-git");
    assert_eq!(ignored_paths(&f.root, &no_cancel()).unwrap(), None);
    assert!(!Explorer::new(f.root.clone(), false).is_ignored(&f.path("README.md")));
}

// ---- every file (p) ----

#[test]
fn in_a_git_repo_lists_what_git_does() {
    let f = Fixture::new("git-files");
    f.git_init();
    std::fs::create_dir_all(f.path("node_modules/pkg")).unwrap();
    std::fs::write(f.path("node_modules/pkg/readme.md"), "").unwrap();
    std::fs::write(f.path(".gitignore"), "node_modules/\n.env\n").unwrap();
    let list = git_files(&f.root, 1000, &no_cancel()).unwrap().unwrap();
    let mut paths = list.paths.clone();
    paths.sort();
    assert_eq!(
        paths,
        [
            ".gitignore",
            "README.md",
            "docs/deep/x.sh",
            "docs/guide.md",
            "file10.md",
            "file2.md"
        ]
    );
    assert!(!list.partial);
    assert!(
        git_files(&f.root, 2, &no_cancel())
            .unwrap()
            .unwrap()
            .partial
    );
    // A folder git ignores lists nothing from git: it is walked instead.
    let walked = list_files(
        &f.path("node_modules"),
        FileScope::Usual,
        &[],
        &no_cancel(),
        FILE_LIMIT,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(walked.paths, ["pkg/readme.md"]);
    // All files: what git ignores too, `.git` still left out.
    let mut all = list_files(
        &f.root,
        FileScope::All,
        &[],
        &no_cancel(),
        FILE_LIMIT,
        &mut |_, _| {},
    )
    .unwrap()
    .paths;
    all.sort();
    assert!(all.contains(&".env".to_string()));
    assert!(all.contains(&"node_modules/pkg/readme.md".to_string()));
    assert!(!all.iter().any(|p| p.starts_with(".git/")));
}

#[test]
fn leaves_out_deleted_files_and_nested_repos() {
    let f = Fixture::new("deleted");
    f.git_init();
    git(&f.root, &["add", "."]);
    git(&f.root, &["commit", "-qm", "x"]);
    std::fs::remove_file(f.path("file2.md")).unwrap();
    std::fs::create_dir(f.path("nested")).unwrap();
    git(&f.path("nested"), &["init", "-q"]);
    std::fs::write(f.path("nested/n.md"), "").unwrap();
    let list = git_files(&f.root, 1000, &no_cancel()).unwrap().unwrap();
    assert!(list.paths.contains(&"README.md".to_string()));
    assert!(!list.paths.contains(&"file2.md".to_string()));
    assert!(!list.paths.iter().any(|p| p.starts_with("nested")));
}

#[test]
fn reports_a_browsed_folder_that_is_gone() {
    let f = Fixture::new("gone-root");
    let result = list_files(
        &f.path("gone"),
        FileScope::Usual,
        &[],
        &no_cancel(),
        FILE_LIMIT,
        &mut |_, _| {},
    );
    assert!(matches!(result, Err(ListError::Io(e)) if e.kind() == io::ErrorKind::NotFound));
}

#[test]
fn outside_a_repo_walks_skipping_git_and_the_skipped_folders_up_to_the_limit() {
    let f = Fixture::new("walk");
    std::os::unix::fs::symlink(f.path("docs"), f.path("linked")).unwrap();
    std::fs::create_dir(f.path("node_modules")).unwrap();
    std::fs::write(f.path("node_modules/x.md"), "").unwrap();
    std::fs::create_dir_all(f.path("docs/.cache")).unwrap();
    std::fs::write(f.path("docs/.cache/y.md"), "").unwrap();
    std::fs::write(f.path(".git/config"), "").unwrap();
    assert_eq!(git_files(&f.root, 1000, &no_cancel()).unwrap(), None);
    // A skipped name is skipped at any depth.
    let skip = ["node_modules".to_string(), ".cache".to_string()];
    let list = list_files(
        &f.root,
        FileScope::Usual,
        &skip,
        &no_cancel(),
        1000,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(
        list.paths,
        [
            ".env",
            "README.md",
            "file10.md",
            "file2.md",
            "docs/guide.md",
            "docs/deep/x.sh"
        ]
    );
    // All files: the skipped folders too, `.git` never.
    let all = list_files(
        &f.root,
        FileScope::All,
        &skip,
        &no_cancel(),
        1000,
        &mut |_, _| {},
    )
    .unwrap();
    assert!(all.paths.contains(&"node_modules/x.md".to_string()));
    assert!(all.paths.contains(&"docs/.cache/y.md".to_string()));
    assert!(!all.paths.iter().any(|p| p.starts_with(".git/")));
    let cut = walk_files(&f.root, 3, &skip, &no_cancel(), &mut |_, _| {}).unwrap();
    assert_eq!(
        (cut.paths.as_slice(), cut.partial),
        (
            &[".env".to_string(), "README.md".into(), "file10.md".into()][..],
            true
        )
    );
    // Stopped (scribe quitting): the walk ends instead of reading on.
    assert!(matches!(
        walk_files(&f.root, 1000, &skip, &AtomicBool::new(true), &mut |_, _| {}),
        Err(ListError::Cancelled)
    ));
}

#[test]
fn a_walk_lists_every_folder_shallowest_first_whatever_it_holds() {
    use std::os::unix::fs::PermissionsExt;
    // As `/` on a server: `opt` holds only folders, its first file deep down.
    let f = Fixture::new("walk-folders");
    let root = f.path("top");
    for dir in ["empty", "etc/ssh", "locked", "opt/tools/bin", "skipped/in"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in ["etc/hosts", "etc/ssh/config", "opt/tools/bin/x"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let locked = root.join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let skip = ["skipped".to_string()];
    let mut first: Option<Vec<String>> = None;
    let list = walk_files(&root, 1000, &skip, &no_cancel(), &mut |_, folders| {
        first.get_or_insert_with(|| folders.to_vec());
    });
    // Readable again before any assertion, so the fixture can be removed.
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let top = ["empty", "etc", "locked", "opt"];
    assert_eq!(first.unwrap(), top, "the top folders are known at once");
    let folders = list.unwrap().folders;
    assert_eq!(folders[..4], top);
    assert_eq!(folders[4..], ["etc/ssh", "opt/tools", "opt/tools/bin"]);
    // The limit on files cuts what is read, not the folders already met.
    let cut = walk_files(&root, 0, &skip, &no_cancel(), &mut |_, _| {}).unwrap();
    assert!(cut.partial);
    assert_eq!(cut.folders[..4], top);
}

/// Browsing `/`: an exited process not yet waited for has a `net` folder that cannot be read
/// (EINVAL, not one of the usual errors). It must not end the walk.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_with_an_odd_error_does_not_end_the_walk() {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let proc = PathBuf::from(format!("/proc/{}", child.id()));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let odd = loop {
        let error = std::fs::read_dir(proc.join("net"))
            .and_then(|read| read.collect::<io::Result<Vec<_>>>())
            .err();
        if error.is_some() || std::time::Instant::now() > until {
            break error;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let list = walk_files(&proc, 100_000, &[], &no_cancel(), &mut |_, _| {});
    child.wait().unwrap();
    assert_eq!(odd.and_then(|e| e.raw_os_error()), Some(libc::EINVAL));
    let list = list.unwrap();
    assert!(list.folders.contains(&"net".to_string()));
    assert!(list.paths.contains(&"status".to_string()));
}

#[test]
fn a_wide_walk_lists_depth_by_depth_in_name_order_however_it_is_cut() {
    // Thirty folders at one depth: read on several threads, taken in name order.
    let f = Fixture::new("wide-walk");
    let root = f.path("wide");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("top.md"), "").unwrap();
    let mut expected = vec!["top.md".to_string()];
    let mut deep = Vec::new();
    for i in 0..30 {
        let folder = format!("d{i:02}");
        std::fs::create_dir_all(root.join(format!("{folder}/sub"))).unwrap();
        for name in ["a.md", "b.md", "sub/c.md"] {
            std::fs::write(root.join(format!("{folder}/{name}")), "").unwrap();
        }
        expected.push(format!("{folder}/a.md"));
        expected.push(format!("{folder}/b.md"));
        deep.push(format!("{folder}/sub/c.md"));
    }
    expected.extend(deep);
    let total = expected.len();
    // After each depth but the last, the files so far: the start of the whole list.
    let mut seen: Vec<usize> = Vec::new();
    let whole = walk_files(&root, total, &[], &no_cancel(), &mut |paths, _| {
        assert_eq!(paths, &expected[..paths.len()]);
        seen.push(paths.len());
    })
    .unwrap();
    assert_eq!(whole.paths, expected);
    assert_eq!(
        seen,
        [1, 61],
        "after the top, then after the thirty folders"
    );
    // Cut nowhere, in a depth's middle, at its end, and just past it.
    for limit in [
        0,
        1,
        2,
        31,
        total - 30,
        total - 29,
        total - 1,
        total,
        total + 1,
    ] {
        let list = walk_files(&root, limit, &[], &no_cancel(), &mut |_, _| {}).unwrap();
        let kept = limit.min(total);
        assert_eq!(list.paths, expected[..kept], "limit {limit}");
        assert_eq!(list.partial, limit < total, "limit {limit}");
    }
}

#[test]
fn in_d_the_banner_sums_the_lines_under_the_folder_on_the_cursor() {
    use scribe::explorer::status::{ChangeKind, ChangeList, ChangedFile, LineCount};
    let f = Fixture::new("folder-lines");
    let changed = |path: &str, added: usize, removed: usize| ChangedFile {
        path: path.to_string(),
        kind: ChangeKind::M,
        base_path: Some(path.to_string()),
        repo_path: path.to_string(),
        lines: Some(LineCount { added, removed }),
    };
    let mut e = Explorer::new(f.root.clone(), false);
    e.marked = true;
    let ticket = e.request_changes();
    let list = ChangeList {
        base: None,
        files: vec![
            changed("README.md", 5, 4),
            changed("docs/deep/x.sh", 2, 0),
            changed("docs/guide.md", 3, 1),
        ],
        partial: false,
    };
    e.take_changes(&ticket, Ok(Some(list))).unwrap();
    let banner = |e: &mut Explorer, focused: bool| text(&e.render(40, 10, focused, None, None)[1]);

    assert!(e.select(&f.path("docs"), Some(10)));
    assert!(text(&e.render(40, 10, true, None, None)[0]).contains("+10 -5"));
    assert!(banner(&mut e, true).starts_with(" docs/ +5 -1"));
    // Unfocused, the cursor is not drawn: the banner is the file's.
    assert!(banner(&mut e, false).starts_with(" File Diff"));

    assert!(e.select(&f.path("docs/deep"), Some(10)));
    assert!(banner(&mut e, true).starts_with(" deep/ +2 -0"));

    assert!(e.select(&f.path("README.md"), Some(10)));
    assert!(banner(&mut e, true).starts_with(" File Diff"));
}
