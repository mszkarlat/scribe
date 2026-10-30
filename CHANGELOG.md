# Changelog

## 0.1.0 (unreleased)

scribe is now one Rust binary: no Node to install, and much faster where it was slow. Starting takes 2 ms instead of 115, the first screen of a document 6 ms instead of 185, a save on disk shows in 3 ms instead of 67, and markdown files of 16 to 64 MB open (in 1 to 4 s) where the TypeScript version could not. Code files are highlighted whole however large (the 128 KB limit is gone), on a thread of their own, so keys never wait for it. Mermaid diagrams are drawn by mermaid-rs-renderer in a helper process instead of a Node worker. The behaviour below is the same as it was; the TypeScript implementation is kept at the `archive/ts-reference` tag, and the benchmarks that compare the two are in `bench/results/`.

`{` / `}` draw the change they step to on a faint tint of the terminal's background (grey when it does not report one), kept until the next step or change, so the current one is easy to find. In `d` the explorer's banner reads "File Diff" with the shown file's change count (`File Diff (5)`, then `(2/5)` while stepping), and `↑ prev` / `↓ next` arrows under it step through the changes when clicked.

Content search: `/` in the explorer (or `s` anywhere in browse mode) lists only the files that contain a text, each with how many lines do, searching as you type. `j` / `k` flip through them; each file opens at its first match, and the document's search is set to the same text, so `n` / `N` and match numbers step through it. In `d` / `D` only the changed files are searched. It needs git: ignored and binary files are skipped. `Esc` ends it (the document's search stays until a second `Esc`). It replaces the explorer's name search; `p` finds a file by name.

Browse a folder: `scribe DIR` (or `scribe` alone, for the working folder) shows an explorer on the left, a collapsible tree of every file and folder, and the file under its cursor on the right as the cursor moves. Tab moves the keys between the two, `t` hides the explorer. In the explorer, `space` opens and closes a folder, as Enter does. `o` in the explorer (or `p` anywhere) finds a file anywhere in the folder by name, in a box that narrows as you type; in a git repo it lists git's files, so ignored folders such as `node_modules` are left out. In a git repo, what `.gitignore` ignores is greyed in the tree (a folder and everything under it).

Markdown from stdin: `cat FILE.md | scribe` or `scribe -` (before, `-` was taken as a file name and failed with "cannot read -"). It is not watched. Quitting no longer hangs when stdin is not a terminal (`scribe f.md < /dev/null`): the `/dev/tty` stream scribe opens for keys is closed on exit.

A config file, `~/.config/scribe/config.toml` (honouring `$XDG_CONFIG_HOME`): `mouse`, `images`, `watch`, `restore` and `wrap` for every run, `max-width` to cap how wide the document is laid out (prose in a wide window), and `[keys]` to remap keys (`x = "q"`). Unknown settings are errors.

`!` runs a shell command without leaving scribe, in the folder under the explorer's cursor, with `$f` set to the path under it (`rm -r "$f"` deletes the highlighted row). Its output shows in the status bar or a panel; `Esc` stops it. Afterwards the folders are read again and the file is reloaded if it changed. A `cd` is followed: a command that ends in another folder makes the explorer browse it (`cd -` goes back). `Tab` completes a program name or a file name. `Enter` on an empty prompt opens the full `$SHELL`.

`J` / `K` scroll half a page (in the explorer, they move the cursor half a page). `d` and `u` no longer do: `d` and `D` are the changed-files keys, and `u` is free. Every change (a save on disk, `r`, coming back from `e`) highlights the rows it touched in green for a moment; the margin markers stay.

In the explorer, `l` opens a box listing every folder below the browsed one, narrowed as you type; `Enter` browses the folder picked (a `cd`), and `h` browses the folder above (`cd ..`). Opening and closing folders in the tree moves to `→` and `←` (and `Enter` / `space`, as before).

`m` shows or hides an info strip at the foot of the explorer: the row under the cursor's permissions, owner and group, size (a folder: how many entries), when it was last changed, and where a symlink points, updated as the cursor moves. With the explorer hidden, `m` says the same in one `ls -la` line. Sizes never take four digits: 1000 MB is shown as 1.0 GB.

The explorer draws a coloured Nerd Font icon before each name, by file name or extension (folders open and closed, `.git`, `node_modules` and `.github` their own); the name keeps its usual colour. Without a Nerd Font the icons are boxes: `icons = false` in the config turns them off.

The explorer is drawn a shade darker than the document: the terminal's own background (as it reports it), darkened by a fifth. Unchanged when the terminal does not report one, or it is black.

`scribe --config` opens the config file in `$VISUAL` / `$EDITOR`, writing it first with every setting commented out at its default when there is none.

`scribe --health` checks what scribe uses (the config, `git`, the editor, the clipboard tool, `$SHELL`, the font diagrams are drawn in, and the terminal's images and background colour), with a sample icon to show whether the font has them. It exits with status 1 only when scribe cannot run (a broken config).

`D` shows only the files that differ from git's last commit (staged, unstaged and untracked) in the explorer, to review what an agent changed file by file, each file read whole. A line under the explorer's header says so, each file ends in a coloured letter (`M` modified, `A` added, `D` deleted, `R` renamed), and deleted files stay listed, dimmed. The file shown stays when it has changes, else the first changed file is shown. `r` in the explorer lists the changes again; `D` again, or `Esc`, lists every file. `d` does the same and also marks, in the margin, everything the file shown differs from `HEAD` by, so a file an agent wrote and then edited is reviewed whole in one pass; a later save still flashes only what it changed. A deleted file is shown as of the last commit.

In `d`, the file shown reads as a whole-file diff against `HEAD`: each removed line is back in red, marked `-`, just above where it was, and new or modified lines are marked with a green `+`. Search and copy take the removed lines too, and `e` on one opens the editor where it was. Markdown is shown as its source while `d` is on, so it is marked line by line, and rendered again once `d` is left.

Deep folders in the explorer: a folder holding only one folder is one row with it (`src/explorer`), as in VS Code; a name too long is cut in the middle so a file keeps its extension; rows deeper than two levels indent one cell a level. `<` and `>` narrow and widen the explorer, and `explorer-width` in the config sets its width at start.

`scribe --diff DIR` starts in `d`: the changed files listed, the file shown marked against `HEAD`. It needs a folder; given a file or stdin it is an error (exit status 2).

`c` copies the whole file (as on disk) to the clipboard. Jump-to-change mode moves from `C` to `z`, so `c` and `C` are not two unrelated keys.

Initial release: a terminal markdown reader with framed code blocks, mermaid diagrams as Kitty images (text listings elsewhere), live reload with follow and jump-to-change modes, mouse selection and copy, case-insensitive search with numbered results, outline, link hints, no-wrap mode, remembered positions and a hand-off to `$EDITOR`. Only `.md` (and `.markdown`) files are rendered as markdown; other files are shown whole as code, unframed: highlighted in the language its extension names, for some 200 languages (`.py`, `.ts`, `.rs`, `.json`, `.yml`, `.sh`…), `Dockerfile`, `Makefile`, `CMakeLists.txt` and shell startup files (`.bashrc`, `.zshrc`) by name, a shell `#!` line as shell, anything else as plain text.
