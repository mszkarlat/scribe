
  # tidewatch
  ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

  ▣ build (https://img.example.com/badge/build-passing-green.svg) ▣ licence
  (https://img.example.com/badge/licence-MIT-blue.svg)

  tidewatch is a fictional command-line tool that prints tide tables for a harbour, written as a test fixture for
  scribe. It has the parts a typical README has: install steps, a usage table, configuration, nested lists, task
  lists, a few emoji, and a footnote.[1]

  ▌ NOTE
  ▌ Tide predictions are estimates. Do not use them for navigation ↔ always check the official tables.

  ## Install

  With Homebrew:

  ╭─ sh ─────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  │ brew install example/tap/tidewatch                                                                               │
  │ tidewatch --version                                                                                              │
  ╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  From source (Rust 1.85 or newer):

  ╭─ sh ─────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  │ git clone https://example.com/tidewatch.git                                                                      │
  │ cd tidewatch && cargo install --path .                                                                           │
  ╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  ## Usage

  ╭──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  │ tidewatch [OPTIONS] <HARBOUR>                                                                                    │
  ╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  ┌──────────────┬─────────┬────────────────────────────────────────┐
  │ Option       │ Default │ Meaning                                │
  ├──────────────┼─────────┼────────────────────────────────────────┤
  │ --days N     │ 1       │ how many days to print                 │
  │ --units m|ft │ m       │ height units                           │
  │ --from DATE  │ today   │ first day, as YYYY-MM-DD               │
  │ --json       │ off     │ print JSON instead of a table          │
  │ --high-only  │ off     │ print only high tides ✔                │
  │ --range      │ off     │ show the low ↔ high range for each day │
  └──────────────┴─────────┴────────────────────────────────────────┘

  Examples:

  1. Today's tides in metres: tidewatch brest
  2. A week in feet, as JSON: tidewatch --days 7 --units ft --json brest
  3. Only the high tides of a given day:
     ╭─ sh ──────────────────────────────────────────────────────────────────────────────────────────────────────────╮
     │ tidewatch --from 2026-11-02 --high-only saint-malo                                                            │
     ╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  ## Output

  ╭──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  │ Brest, Sunday 2 November 2026 (UTC+1)                                                                            │
  │   03:12  low   1.40 m                                                                                            │
  │   09:27  high  6.85 m                                                                                            │
  │   15:41  low   1.22 m                                                                                            │
  │   21:53  high  7.02 m                                                                                            │
  ╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  Heights are relative to chart datum. Times are local; a day that crosses a clock change shows both offsets.

  ## Configuration

  ~/.config/tidewatch/config.toml:

  ╭─ toml ───────────────────────────────────────────────────────────────────────────────────────────────────────────╮
  │ harbour = "brest"      # used when no harbour is given                                                           │
  │ units = "m"                                                                                                      │
  │ days = 3                                                                                                         │
  │                                                                                                                  │
  │ [colours]                                                                                                        │
  │ high = "cyan"                                                                                                    │
  │ low = "yellow"                                                                                                   │
  ╰──────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

  ## Harbours

  Harbours are grouped by coast:

  • Atlantic
    ◦ Brittany
      ▪ Brest
      ▪ Concarneau
      ▪ Saint-Malo
    ◦ Bay of Biscay
      ▪ La Rochelle
      ▪ Arcachon
  • Channel
    ◦ Normandy
      ▪ Cherbourg
      ▪ Le Havre
  • Mediterranean (tides under 40 cm; printed for completeness)

  See the full list with tidewatch --list, or the data source at
  https://data.example.com/tides/harbours/europe/atlantic-and-channel/v2/stations.json?format=json&include=all.

  ## Roadmap

  • [✓] Tables for 120 harbours
  • [✓] JSON output
  • [ ] Moon phase column
  • [ ] Graphical output (dropped: use --json with a plotting tool)
  • [ ] Calendar export (.ics)

  ## Contributing

  Bug reports and pull requests are welcome. Please:

  1. run cargo fmt and cargo clippy -- -D warnings;
  2. add a test for a behaviour change;
  3. keep commits small, with a message that says why.

  <details>
  <summary>Release checklist</summary>

  • bump version in Cargo.toml
  • update CHANGELOG.md
  • tag vX.Y.Z and push

  </details>

  ## Licence

  MIT © 2026 the tidewatch authors.

  ────────────────────
  [1] Harmonic constants come from a public dataset; see DATA.md for the source and its licence.