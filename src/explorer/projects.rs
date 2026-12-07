// The project box's list (`p`): the git projects under the config's `project-roots`, kept for the
// session. Each time the box opens they are walked again in the background, the list held shown
// meanwhile, so a project cloned since turns up without a restart. Closing the box does not stop
// a walk: on a home folder it can take seconds, and reopening would start it over. The walk itself is
// `files::walk_repos`, run by the run loop; this holds only which walk is current and its result.
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::document::{Block, Doc, Lines};

use super::files::git_files;
use super::finder::Listed;
use super::load::{Loaded, notice};
use super::pane::{Ticket, is_current};

/// Most files the preview asks git for: a bound on its time in a huge monorepo.
const PREVIEW_FILES: usize = 20_000;
/// Most rows the preview's tree shows; the rest are counted on its last row.
const PREVIEW_ROWS: usize = 500;

#[derive(Debug, Default)]
pub struct Projects {
    list: Option<Listed>,
    /// The walk running, if any.
    ticket: Option<Ticket>,
    /// The box opened since the last walk began: walk again.
    wanted: bool,
    next_ticket: u64,
}

impl Projects {
    /// The box opened: the projects are walked again unless a walk is running already.
    pub fn want(&mut self) {
        self.wanted = true;
    }

    /// A ticket for walking, when one is wanted and none runs.
    pub fn request(&mut self) -> Option<Ticket> {
        if !self.wanted || self.ticket.is_some() {
            return None;
        }
        self.wanted = false;
        self.next_ticket += 1;
        let ticket = Ticket::new(self.next_ticket);
        self.ticket = Some(ticket.clone());
        Some(ticket)
    }

    /// Whether `ticket` is the walk running: its progress is still wanted.
    pub fn is_listing(&self, ticket: &Ticket) -> bool {
        let mut held = self.ticket.clone();
        is_current(&mut held, ticket)
    }

    /// A walk ended. False when it was not the current one (nothing changes); a failure keeps the
    /// list held and is returned for the box to show.
    pub fn take(
        &mut self,
        ticket: &Ticket,
        result: Result<Listed, String>,
    ) -> Result<bool, String> {
        if !is_current(&mut self.ticket, ticket) {
            return Ok(false);
        }
        self.list = Some(result?);
        Ok(true)
    }

    /// The projects last walked, if any.
    pub fn list(&self) -> Option<&Listed> {
        self.list.as_ref()
    }

    /// Whether a walk is running.
    pub fn listing(&self) -> bool {
        self.ticket.is_some()
    }
}

/// The project box's preview of the project at `root`: its files as git lists them (tracked, and
/// untracked ones it does not ignore) as an indented tree, folders first. Never fails: what goes
/// wrong is a notice. Runs on the preview thread.
pub fn preview_project(root: &Path) -> Loaded {
    let listed = git_files(root, PREVIEW_FILES, &AtomicBool::new(false));
    let list = match listed {
        Ok(Some(list)) => list,
        Ok(None) => return notice("not a git work tree"),
        Err(e) => return notice(&format!("cannot list the files: {e}")),
    };
    if list.paths.is_empty() {
        return notice("no files");
    }
    let mut tree = project_tree(&list.paths, PREVIEW_ROWS);
    if list.partial {
        tree.push_str(&format!("… more than {PREVIEW_FILES} files\n"));
    }
    let rows = tree.lines().count();
    let code = Block::Code {
        lang: None,
        value: tree.clone(),
        bare: true,
        lines: Lines {
            start: 1,
            end: rows,
        },
    };
    Loaded {
        doc: Doc { blocks: vec![code] },
        source: tree,
        text: false,
    }
}

/// A folder of the preview's tree.
#[derive(Debug, Default)]
struct Node {
    folders: BTreeMap<String, Node>,
    files: Vec<String>,
}

/// `paths` (relative, `/`-separated) as an indented tree, two spaces a level, a folder's name
/// ending in `/`; in each folder its folders first, then its files, each by name, case ignored. At
/// most `max_rows` rows, the last of them counting those left out.
fn project_tree(paths: &[String], max_rows: usize) -> String {
    let mut root = Node::default();
    for path in paths {
        let mut node = &mut root;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                node.files.push(part.to_string());
                break;
            }
            node = node.folders.entry(part.to_string()).or_default();
        }
    }
    let mut rows = Vec::new();
    tree_rows(&root, 0, &mut rows);
    if rows.len() > max_rows {
        let kept = max_rows.saturating_sub(1);
        let more = rows.len() - kept;
        rows.truncate(kept);
        rows.push(format!("… {more} more"));
    }
    let mut text = rows.join("\n");
    text.push('\n');
    text
}

/// The rows of `node`'s folders (each followed by its own) and files, at `depth`.
fn tree_rows(node: &Node, depth: usize, rows: &mut Vec<String>) {
    let indent = "  ".repeat(depth);
    let mut folders: Vec<(&String, &Node)> = node.folders.iter().collect();
    folders.sort_by_key(|(name, _)| name.to_lowercase());
    for (name, folder) in folders {
        rows.push(format!("{indent}{name}/"));
        tree_rows(folder, depth + 1, rows);
    }
    let mut files: Vec<&String> = node.files.iter().collect();
    files.sort_by_key(|name| name.to_lowercase());
    for name in files {
        rows.push(format!("{indent}{name}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explorer::files::{FileList, ListedFrom};
    use crate::explorer::finder::FinderKind;

    fn listed(paths: &[&str]) -> Listed {
        let list = FileList {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            from: ListedFrom::Walk,
            partial: false,
        };
        Listed::new(list, FinderKind::Project)
    }

    #[test]
    fn each_opening_walks_once_and_only_the_current_walk_lands() {
        let mut projects = Projects::default();
        assert!(projects.request().is_none(), "not wanted yet");
        projects.want();
        let first = projects.request().expect("a walk");
        projects.want();
        assert!(projects.request().is_none(), "one at a time");
        assert!(projects.is_listing(&first));
        assert_eq!(projects.take(&first, Ok(listed(&["/a"]))), Ok(true));
        assert!(!projects.listing());
        let second = projects.request().expect("wanted while the first ran");
        assert_eq!(projects.take(&first, Ok(listed(&["/b"]))), Ok(false));
        assert_eq!(
            projects.take(&second, Err("denied".into())),
            Err("denied".into())
        );
        let kept = &projects.list().expect("held").search(FinderKind::Project);
        assert_eq!(
            kept.map(|s| s.list.paths.clone()),
            Some(vec!["/a".to_string()])
        );
    }

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn the_tree_puts_folders_first_and_ignores_case() {
        let files = paths(&[
            "README.md",
            "src/main.rs",
            "src/ui/run.rs",
            "build.rs",
            "Docs/a.md",
        ]);
        assert_eq!(
            project_tree(&files, 100),
            "Docs/\n  a.md\nsrc/\n  ui/\n    run.rs\n  main.rs\nbuild.rs\nREADME.md\n"
        );
    }

    #[test]
    fn the_tree_counts_the_rows_left_out_on_its_last_row() {
        let files = paths(&["a", "b", "c", "d"]);
        assert_eq!(project_tree(&files, 3), "a\nb\n… 2 more\n");
        assert_eq!(project_tree(&files, 4), "a\nb\nc\nd\n");
    }

    #[test]
    fn the_preview_lists_a_projects_files_and_says_when_it_is_not_one() {
        let (root, git) = crate::explorer::test_repo::temp_repo("project-preview");
        assert_eq!(preview_project(&root), notice("not a git work tree"));
        git(&["init", "-q"]);
        assert_eq!(preview_project(&root), notice("no files"));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join(".gitignore"), "out/\n").unwrap();
        std::fs::create_dir_all(root.join("out")).unwrap();
        std::fs::write(root.join("out/x"), "").unwrap();
        assert_eq!(
            preview_project(&root).source,
            "src/\n  lib.rs\n.gitignore\nREADME.md\n"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
