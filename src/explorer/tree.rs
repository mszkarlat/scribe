// The explorer's file tree: every entry of a folder (hidden ones too), flattened into the rows
// that are visible. A folder is read when it is opened; a closed one is only peeked at (its first
// two entries), to see whether it holds only one folder: such a chain is one row (`src/explorer`),
// as in VS Code. With
// `show_only`, the entries come from a list of files instead of the disk (the changed-files mode),
// so a deleted file can be listed. Opening a folder reads it again; the explorer's watcher
// (`explorer/watch.rs`) compares the folders read with the disk.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Dir,
    File,
    /// A folder that could not be read: the row says why.
    Error,
}

/// One visible row of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    /// Absolute path (for an error row: the folder that could not be read; for a chain of
    /// folders: the last).
    pub path: PathBuf,
    /// The entry's name; for a chain of folders each holding only the next, their names joined
    /// with `/`.
    pub name: String,
    /// 0 for entries of the root folder.
    pub depth: usize,
    pub kind: RowKind,
    /// A folder that is expanded.
    pub open: bool,
}

/// One entry of a folder, as the filesystem gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
}

/// The filesystem calls the tree makes, a trait so tests can play a filesystem.
pub trait TreeFs {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>>;
    /// Follows symlinks: whether the target is a folder (an error for a broken link).
    fn is_dir(&self, path: &Path) -> io::Result<bool>;
    /// At most two of the folder's entries: enough to tell whether it holds only one.
    fn first_two(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        let mut entries = self.read_dir(path)?;
        entries.truncate(2);
        Ok(entries)
    }
}

/// The real filesystem.
pub struct DiskFs;

impl TreeFs for DiskFs {
    fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        std::fs::read_dir(path)?.map(entry_info).collect()
    }

    fn is_dir(&self, path: &Path) -> io::Result<bool> {
        Ok(std::fs::metadata(path)?.is_dir())
    }

    fn first_two(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
        std::fs::read_dir(path)?.take(2).map(entry_info).collect()
    }
}

fn entry_info(entry: io::Result<std::fs::DirEntry>) -> io::Result<DirEntryInfo> {
    let entry = entry?;
    let kind = entry.file_type()?;
    Ok(DirEntryInfo {
        name: entry.file_name().to_string_lossy().into_owned(),
        is_dir: kind.is_dir(),
        is_symlink: kind.is_symlink(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
}

#[derive(Clone, Debug)]
enum Listing {
    Entries(Vec<Entry>),
    Error(String),
}

/// Most folders one row stands for: a symlink to a folder above would otherwise chain for ever.
const MAX_CHAIN: usize = 64;

/// A name as runs of digits and of everything else, for natural order (2 before 10).
type NameKey = Vec<(bool, String)>;

fn chunks(name: &str) -> NameKey {
    let mut out: NameKey = Vec::new();
    for c in name.chars() {
        let digit = c.is_ascii_digit();
        match out.last_mut() {
            Some((d, text)) if *d == digit => text.push(c),
            _ => out.push((digit, c.to_string())),
        }
    }
    out
}

/// Two names' keys in natural order: numbers compared by value.
fn natural(ca: &NameKey, cb: &NameKey) -> Ordering {
    for ((da, ta), (db, tb)) in ca.iter().zip(cb.iter()) {
        let order = if *da && *db {
            let (na, nb) = (ta.trim_start_matches('0'), tb.trim_start_matches('0'));
            na.len().cmp(&nb.len()).then_with(|| na.cmp(nb))
        } else {
            ta.cmp(tb)
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    ca.len().cmp(&cb.len())
}

/// Folders first, then files; each by name, ignoring case, numbers in numeric order (2 before 10);
/// names equal so are ordered by their bytes, so the order is total. Each name's key is made once:
/// this runs on the UI thread whenever a watched folder changes.
fn sorted(entries: Vec<Entry>) -> Vec<Entry> {
    let mut keyed: Vec<(NameKey, Entry)> = entries
        .into_iter()
        .map(|entry| (chunks(&entry.name.to_lowercase()), entry))
        .collect();
    keyed.sort_by(|(ka, a), (kb, b)| {
        b.dir
            .cmp(&a.dir)
            .then_with(|| natural(ka, kb))
            .then_with(|| a.name.cmp(&b.name))
    });
    keyed.into_iter().map(|(_, entry)| entry).collect()
}

pub struct FileTree {
    root: PathBuf,
    fs: Box<dyn TreeFs>,
    /// Folder path → its entries, read when first shown and again each time it is opened (and
    /// after `refresh`).
    listings: HashMap<PathBuf, Listing>,
    /// Closed folder → the one folder it holds, if that is all it holds (see `first_two`).
    peeked: HashMap<PathBuf, Option<Entry>>,
    expanded: HashSet<PathBuf>,
    cache: Option<Vec<TreeRow>>,
    /// Folder path → its entries, built from `show_only`'s files; None while listing the disk.
    only: Option<HashMap<PathBuf, Vec<Entry>>>,
}

impl FileTree {
    pub fn new(root: PathBuf, fs: Box<dyn TreeFs>) -> FileTree {
        FileTree {
            root,
            fs,
            listings: HashMap::new(),
            peeked: HashMap::new(),
            expanded: HashSet::new(),
            cache: None,
            only: None,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The visible rows, top to bottom: the root's entries, and the entries of every open folder
    /// under its folder.
    pub fn rows(&mut self) -> &[TreeRow] {
        if self.cache.is_none() {
            let rows = self.build_rows();
            self.cache = Some(rows);
        }
        self.cache.as_deref().unwrap_or_default()
    }

    fn build_rows(&mut self) -> Vec<TreeRow> {
        let mut out = Vec::new();
        // Depth first without recursion: a deep chain of open folders must not exhaust the stack.
        let mut stack: Vec<(PathBuf, usize, usize)> = vec![(self.root.clone(), 0, 0)];
        while let Some((dir, depth, index)) = stack.last().cloned() {
            self.ensure_listing(&dir);
            let last = stack.len() - 1;
            stack[last].2 += 1;
            let entry = match self.listed(&dir) {
                Err(message) => {
                    if index == 0 {
                        out.push(TreeRow {
                            path: dir,
                            name: message.to_string(),
                            depth,
                            kind: RowKind::Error,
                            open: false,
                        });
                    } else {
                        stack.pop();
                    }
                    continue;
                }
                Ok(entries) => entries.get(index).cloned(),
            };
            let Some(e) = entry else {
                stack.pop();
                continue;
            };
            let (path, name) = if e.dir {
                self.chain(&e)
            } else {
                (e.path.clone(), e.name.clone())
            };
            let open = e.dir && self.expanded.contains(&path);
            let kind = if e.dir { RowKind::Dir } else { RowKind::File };
            out.push(TreeRow {
                path: path.clone(),
                name,
                depth,
                kind,
                open,
            });
            if open {
                stack.push((path, depth + 1, 0));
            }
        }
        out
    }

    /// Folder `e`, followed down while each folder holds only one entry and that is a folder.
    fn chain(&mut self, e: &Entry) -> (PathBuf, String) {
        let mut path = e.path.clone();
        let mut name = e.name.clone();
        for _ in 0..MAX_CHAIN {
            let Some(only) = self.only_folder(&path) else {
                break;
            };
            path = only.path;
            name = format!("{name}/{}", only.name);
        }
        (path, name)
    }

    /// The one folder `dir` holds, if that is all it holds. A folder not read yet is peeked at.
    fn only_folder(&mut self, dir: &Path) -> Option<Entry> {
        if self.only.is_some() || self.listings.contains_key(dir) {
            return match self.listed(dir) {
                Ok([single]) if single.dir => Some(single.clone()),
                _ => None,
            };
        }
        if let Some(known) = self.peeked.get(dir) {
            return known.clone();
        }
        let found = self.peek(dir);
        self.peeked.insert(dir.to_path_buf(), found.clone());
        found
    }

    /// An unreadable folder ends a chain: opening it reads it again and its row says why.
    fn peek(&self, dir: &Path) -> Option<Entry> {
        let entries = self.fs.first_two(dir).ok()?;
        let [info] = entries.as_slice() else {
            return None;
        };
        let entry = self.entry_in(dir, info.clone());
        entry.dir.then_some(entry)
    }

    /// A symlink is shown as what it points to; a broken one as a file (opening it says why).
    fn entry_in(&self, dir: &Path, info: DirEntryInfo) -> Entry {
        let path = dir.join(&info.name);
        let is_dir = if info.is_symlink {
            self.fs.is_dir(&path).unwrap_or(false)
        } else {
            info.is_dir
        };
        Entry {
            name: info.name,
            path,
            dir: is_dir,
        }
    }

    /// A folder's entries (or why it could not be read), once `ensure_listing` read it.
    fn listed(&self, dir: &Path) -> Result<&[Entry], &str> {
        if let Some(only) = &self.only {
            return Ok(only.get(dir).map(Vec::as_slice).unwrap_or_default());
        }
        match self.listings.get(dir) {
            Some(Listing::Entries(entries)) => Ok(entries),
            Some(Listing::Error(message)) => Err(message),
            None => Ok(&[]),
        }
    }

    /// Read `dir` from the filesystem unless it is read already (or the tree lists `only`).
    fn ensure_listing(&mut self, dir: &Path) {
        if self.only.is_some() || self.listings.contains_key(dir) {
            return;
        }
        let listing = match self.fs.read_dir(dir) {
            Ok(entries) => {
                let out = entries.into_iter().map(|d| self.entry_in(dir, d));
                Listing::Entries(sorted(out.collect()))
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                Listing::Error("(permission denied)".into())
            }
            Err(e) => Listing::Error(format!("(cannot read: {e})")),
        };
        self.listings.insert(dir.to_path_buf(), listing);
    }

    pub fn is_open(&self, dir: &Path) -> bool {
        self.expanded.contains(dir)
    }

    /// Open a folder. It is read again, so it shows what is on disk now, also when it was read
    /// before (closed, or on screen to see whether it chains).
    pub fn expand(&mut self, dir: &Path) {
        if self.expanded.insert(dir.to_path_buf()) {
            self.cache = None;
            self.listings.remove(dir);
            self.peeked.remove(dir);
        }
    }

    pub fn collapse(&mut self, dir: &Path) {
        if self.expanded.remove(dir) {
            self.cache = None;
        }
    }

    /// The folder holding `path`, or None for an entry of the root (or a path outside it).
    pub fn parent_of(&self, path: &Path) -> Option<PathBuf> {
        let parent = path.parent()?;
        if parent == self.root || !self.contains(parent) {
            return None;
        }
        Some(parent.to_path_buf())
    }

    /// Open every folder between the root and `path`, so its row is visible.
    pub fn reveal(&mut self, path: &Path) {
        let mut p = self.parent_of(path);
        while let Some(dir) = p {
            p = self.parent_of(&dir);
            self.expand(&dir);
        }
    }

    fn contains(&self, path: &Path) -> bool {
        path != self.root && path.starts_with(&self.root)
    }

    /// List only `paths` (relative to the root, `/`-separated) and the folders holding them, each
    /// folder open when first listed (one closed meanwhile stays closed when listed again); None
    /// lists the disk again, the folders opened meanwhile staying open while they exist.
    pub fn show_only(&mut self, paths: Option<&[String]>) {
        self.cache = None;
        let Some(paths) = paths else {
            self.only = None;
            self.forget_deleted_folders();
            return;
        };
        let before = self.only.take();
        let mut only: HashMap<PathBuf, Vec<Entry>> = HashMap::new();
        for rel in paths {
            let parts: Vec<&str> = rel.split('/').collect();
            let mut dir = self.root.clone();
            for (i, part) in parts.iter().enumerate() {
                let path = dir.join(part);
                let is_dir = i + 1 < parts.len();
                if !is_dir {
                    only.entry(dir.clone()).or_default().push(Entry {
                        name: part.to_string(),
                        path: path.clone(),
                        dir: false,
                    });
                } else if !only.contains_key(&path) {
                    // A folder is added once, when the first file under it is.
                    only.entry(dir.clone()).or_default().push(Entry {
                        name: part.to_string(),
                        path: path.clone(),
                        dir: true,
                    });
                    only.insert(path.clone(), Vec::new());
                    if !before.as_ref().is_some_and(|b| b.contains_key(&path)) {
                        self.expanded.insert(path.clone());
                    }
                }
                dir = path;
            }
        }
        for entries in only.values_mut() {
            *entries = sorted(std::mem::take(entries));
        }
        self.only = Some(only);
    }

    /// Listing `show_only`'s files rather than the disk.
    pub fn filtered(&self) -> bool {
        self.only.is_some()
    }

    /// Every file `show_only` lists, in the tree's order, closed folders included; none when the
    /// tree lists the disk.
    pub fn listed_files(&self) -> Vec<PathBuf> {
        let Some(only) = &self.only else {
            return Vec::new();
        };
        let mut out = Vec::new();
        // Depth first without recursion, as `build_rows`.
        let mut stack: Vec<(&Path, usize)> = vec![(self.root.as_path(), 0)];
        while let Some((dir, index)) = stack.last().copied() {
            let entries = only.get(dir).map(Vec::as_slice).unwrap_or_default();
            let Some(entry) = entries.get(index) else {
                stack.pop();
                continue;
            };
            let last = stack.len() - 1;
            stack[last].1 += 1;
            if entry.dir {
                stack.push((entry.path.as_path(), 0));
            } else {
                out.push(entry.path.clone());
            }
        }
        out
    }

    /// Read the folders again (files added or removed since); open folders stay open while they
    /// exist.
    pub fn refresh(&mut self) {
        self.listings.clear();
        self.peeked.clear();
        self.cache = None;
        // Listing changed files: the caller lists them again (`show_only`).
        if self.only.is_some() {
            return;
        }
        self.forget_deleted_folders();
    }

    /// A folder deleted meanwhile is forgotten: if it comes back (a checkout), it comes back closed.
    fn forget_deleted_folders(&mut self) {
        let fs = &self.fs;
        self.expanded.retain(|dir| fs.is_dir(dir).unwrap_or(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_ignores_case_and_reads_numbers() {
        let entries = ["file10.md", "README.md", "file2.md", ".env"].map(|name| Entry {
            name: name.to_string(),
            path: PathBuf::from(name),
            dir: false,
        });
        let names: Vec<String> = sorted(entries.to_vec())
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, [".env", "file2.md", "file10.md", "README.md"]);
    }

    /// Two closed folders under the root: `big` holds many files, `chain` only `next`.
    struct Peeked {
        full_reads: std::rc::Rc<std::cell::RefCell<Vec<PathBuf>>>,
    }

    impl TreeFs for Peeked {
        fn read_dir(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
            self.full_reads.borrow_mut().push(path.to_path_buf());
            let folder = |name: &str| DirEntryInfo {
                name: name.to_string(),
                is_dir: true,
                is_symlink: false,
            };
            let file = |i: usize| DirEntryInfo {
                name: format!("f{i}"),
                is_dir: false,
                is_symlink: false,
            };
            Ok(match path.file_name().and_then(|n| n.to_str()) {
                Some("r") => vec![folder("big"), folder("chain")],
                Some("big") => (0..1000).map(file).collect(),
                Some("chain") => vec![folder("next")],
                _ => vec![file(0), file(1)],
            })
        }

        fn is_dir(&self, _: &Path) -> io::Result<bool> {
            Ok(true)
        }

        fn first_two(&self, path: &Path) -> io::Result<Vec<DirEntryInfo>> {
            let mut entries = self.read_dir(path)?;
            self.full_reads.borrow_mut().pop();
            entries.truncate(2);
            Ok(entries)
        }
    }

    #[test]
    fn a_closed_folder_is_peeked_at_and_read_in_full_only_when_opened() {
        let full_reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let fs = Peeked {
            full_reads: full_reads.clone(),
        };
        let mut tree = FileTree::new(PathBuf::from("/r"), Box::new(fs));
        let names: Vec<String> = tree.rows().iter().map(|r| r.name.clone()).collect();
        assert_eq!(names, ["big", "chain/next"]);
        assert_eq!(*full_reads.borrow(), [PathBuf::from("/r")]);
        tree.expand(Path::new("/r/big"));
        assert_eq!(tree.rows().len(), 1002);
        assert!(full_reads.borrow().contains(&PathBuf::from("/r/big")));
    }
}
