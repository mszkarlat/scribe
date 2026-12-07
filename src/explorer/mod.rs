// Browse mode's explorer: the file tree, its listings (git or a walk), loading a picked file, the
// find-a-file, cd and project boxes and the find box's preview thread, icons, the `m` info, the pane that
// draws it all, and the watcher that keeps the tree in step with the disk.
pub mod commits;
pub mod files;
pub mod finder;
pub mod grep;
pub mod icons;
pub mod load;
pub mod meta;
pub mod modes;
pub mod pane;
pub mod preview;
pub mod projects;
pub mod status;
#[cfg(test)]
pub mod test_repo;
pub mod tree;
pub mod watch;
