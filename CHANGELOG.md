# Changelog

## 0.1.0 (unreleased)

First release: a terminal markdown reader, one Rust binary with nothing to install. It was first written in TypeScript (kept at the `archive/ts-reference` tag); the Rust port behaves the same and is much faster: start-up 2 ms instead of 115, first screen 6 ms instead of 185, a save on disk shown in 3 ms instead of 67, and markdown files of 16 to 64 MB open in 1 to 4 s where TypeScript could not. Benchmarks are in `bench/results/`.

- **Reading:** framed code blocks; mermaid diagrams as Kitty images, text listings elsewhere; search with numbered results, outline, link hints, no-wrap mode, mouse selection and copy, `c` to copy the whole file; remembered positions; `e` hands off to `$EDITOR`.
- **Any file:** non-markdown files are shown whole as code, highlighted in some 200 languages, however large, on a thread of their own.
- **Live reload:** changes flash green and leave margin markers; follow (`F`) and jump-to-change (`z`) modes; `{` `}` step through changes.
- **Browse a folder:** `scribe DIR` shows an explorer beside the file; find by name (`o` / `p`), content search (`/` / `s`, through `git grep`), `cd` with `l` / `h`, an info strip (`m`), Nerd Font icons, gitignored files greyed.
- **Review changes:** `D` lists only the files that differ from `HEAD`; `d` also shows the file as a diff against `HEAD`, removed lines back in red; `scribe --diff DIR` starts there.
- **Commands:** `!` runs a shell command in the folder under the cursor with `$f` set to its path.
- **stdin:** `cat FILE.md | scribe` or `scribe -`.
- **Config:** `~/.config/scribe/config.toml` (strict), `[keys]` remaps, `scribe --config` and `scribe --health`.
