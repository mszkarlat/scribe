// The content search (`/` in the explorer, `s`): the types the explorer pane holds. Running
// `git grep` is M6's; the pane only needs the result's shape.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepHit {
    /// Relative to the browsed folder, `/`-separated.
    pub path: String,
    /// Lines in the file that contain the text.
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrepResult {
    /// In git's order (by path).
    pub hits: Vec<GrepHit>,
    /// The listing limit was reached: more files match than listed.
    pub partial: bool,
}
