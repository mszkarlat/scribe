// What differs from HEAD (`d` / `D`): the types the explorer pane holds. Listing the changes
// (`git status`) is M6's; the pane only needs their shape.

/// How a file differs from HEAD: modified, added, deleted, renamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    M,
    A,
    D,
    R,
}

impl ChangeKind {
    pub fn letter(self) -> &'static str {
        match self {
            ChangeKind::M => "M",
            ChangeKind::A => "A",
            ChangeKind::D => "D",
            ChangeKind::R => "R",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    /// Relative to the browsed folder, `/`-separated.
    pub path: String,
    pub kind: ChangeKind,
    /// Its path in HEAD, relative to the repo root (for `git show HEAD:<path>`); None when HEAD
    /// has none.
    pub head_path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeList {
    /// Sorted by path.
    pub files: Vec<ChangedFile>,
    /// The listing limit was reached: there are more changes than listed.
    pub partial: bool,
}
