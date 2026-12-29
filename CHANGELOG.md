# Changelog

## 0.2.0

- **Commands (`!`) run in the folder you are browsing**, not the one under the explorer's cursor, and the prompt names it (`~/code/scribe $ `). They follow you through `l`, `h`, `p` and `cd`, and run in a file's folder after you open it with `o`, while it is shown. `$f` is still the path under the cursor.
- **New versions:** when a newer release is out, scribe says so after you quit, at most once a day, with how to update your copy. `scribe update` updates a copy from the shell installer; Homebrew and cargo copies are left to their own tools. It asks GitHub at most once a day, through `curl`; `update-check = false` in the config turns it off. To open a file or folder named `update`, write `scribe ./update`.
- **Live reload is faster:** a save shows as soon as its writer closes the file (on macOS, a save that only adds to the end), and one that renames a new file over the old one, as many editors do, no longer waits 200 ms.
- **Finding folders (`l`):** outside a git repo every folder is listed, those nearest the top first; some, such as `/opt`, came far down the list, and empty or unreadable ones were missing.
- **Fixed:** one folder that cannot be read no longer stops the `o`, `l` and `p` boxes with `Invalid argument (os error 22)`.
- **Fixed:** in PuTTY and mRemoteNG, no rows are left on screen when you move between files.

## 0.1.0

First release: a terminal markdown reader, one Rust binary with nothing to install.

- **Reading:** `space` / `PgDn` / `Ctrl-F` and `PgUp` / `Ctrl-B` page; framed code blocks; mermaid diagrams as Kitty images, text listings elsewhere; search with numbered results, outline, link hints, no-wrap mode, mouse selection and copy, `C` to copy the whole file; remembered positions; `e` hands off to `$EDITOR`.
- **Any file:** non-markdown files are shown whole as code, highlighted in some 200 languages, however large, on a thread of their own.
- **Line numbers:** `L` shows or hides source line numbers (on for code files, off for markdown at the start), and `:50` goes to line 50.
- **Live reload:** changes flash green and leave margin markers; follow (`F`) and jump-to-change (`z`) modes; `{` `}` (or the mouse's forward / back buttons) step through changes.
- **Browse a folder:** `scribe DIR` shows an explorer beside the file, or above it in a window under 80 columns; find by name (`o`, `Tab` for ignored files too; closest and shallowest match first, then the files in a folder whose name holds the query, a preview of the selected file beside the list on a large screen, scrolled with `Shift-↑` / `Shift-↓` or the wheel; in it and the `p` / `l` / `b` boxes a click selects a match, a double click picks it, the wheel over the list scrolls it), a project box (`p`: the git projects under `project-roots`, at any depth, the selected one's top folder previewed as the explorer draws it; picking one browses it; `l` previews the selected folder the same way), content search (`/` / `s`, through `git grep`), `cd` with `l` / `h`, `Tab` or `←` / `→` to move between the explorer and the file, `<` / `>` or a drag of its border to resize the explorer, an info strip (`m`), Nerd Font icons, gitignored files greyed.
- **Review changes:** `c` lists only the files that differ from `HEAD`; `d` also shows the file as a diff against `HEAD`, removed lines back in their syntax colours on red-tinted rows and added ones on green, with lines added and removed for the shown file, for the folder under the cursor and for all changes; `{` `}` step through the changes and, past a file's last change, straight on to the next file; with nothing changed, no file is shown; the list follows edits, new and deleted files and commits as they happen (every file a coding agent touches shows without a key); `scribe --diff DIR` starts there. `a` lists every file again. `b` picks what `c` / `d` show: one commit's changes (each file as it committed it, read-only), or a run of commits marked with `Space` at one end and `Enter` at the other, so several commits' work reads as one diff; a run up to the work tree row includes the uncommitted edits; on a large screen the box previews the files the pick would compare, with their letters and line counts. `PgUp` pages up (`b` no longer does). In a git folder a bar under the tree shows `All`, `Changed` or `Diff`, each with its key (its first letter) in bold, a click switches views, and the status bar names the view in a blue tag on its own shade of the terminal's background.
- **Commands:** `!` runs a shell command in the folder under the cursor with `$f` set to its path.
- **stdin:** `cat FILE.md | scribe` or `scribe -`.
- **Config:** `~/.config/scribe/config.toml` (strict), `[keys]` remaps, `scribe --config` and `scribe --health`.
- **Platforms:** macOS and Linux, arm64 and x86_64; the Linux archives need glibc 2.34 or newer (RHEL 9, Debian 12, Ubuntu 22.04 and later).
