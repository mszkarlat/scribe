# scribe TODO

What is planned next. Deliberately short: three things a reader in the spirit of glow should have, chosen on 2026-10-02. Everything else that was listed here (ideas, and known limitations from the two code reviews) is parked in `BACKLOG.md` until real use shows what matters. What is built, and why, is in `PLAN.md`.

- [x] **Browse a folder.** `scribe DIR`, and `scribe` with no argument in a terminal: an explorer pane on the left (every file, a collapsible tree), the file under its cursor shown on the right as it moves (done 2026-10-20)
- [ ] **Read from stdin.** `cat FILE | scribe` and `scribe -`. Today `-` is accepted as a file name and then fails with "cannot read -". No file watching in that case
- [ ] **A config file with a width cap.** `~/.config/scribe/config.toml` (honouring `$XDG_CONFIG_HOME`) for the preferences that are flags today (mouse, images, watch, restore, no-wrap), plus a maximum text width: scribe always fills the pane, which makes prose hard to read in a wide window, where glow caps the width
