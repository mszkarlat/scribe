#!/usr/bin/env python3
"""Benchmark scribe binaries against each other, from the outside.

usage (from the repo root):
  python3 bench/bench.py --target rust=target/release/scribe
  python3 bench/bench.py --target rust=target/release/scribe --quick --only startup,piped
  python3 bench/bench.py --target old=/path/to/old/scribe --target new=target/release/scribe --json bench/results/DATE.json

Each --target is NAME=COMMAND, run from the repo root; build first (`cargo build --release`).
Every benchmark drives the binary as a user would (a pseudo-terminal, keys, files on disk), so
the same run measures any two builds. Results are kept in bench/results.

Benchmarks (see BENCHMARKS for what each measures):
  startup piped first-paint highlight scroll search reload explorer diagram sweep

Times are the median of --runs runs unless a metric says p95. Each wait is capped by
--timeout; a size sweep stops at the first size that times out or fails.
"""
from __future__ import annotations

import argparse
import json
import os
import platform
import shlex
import shutil
import statistics
import sys
import tempfile
import time
from collections.abc import Callable
from dataclasses import asdict, dataclass, field
from pathlib import Path

import fixtures
from fixtures import ARCHITECTURE, CODE_SAMPLE, FLOWCHART, KB, MARKDOWN_FILLER, MB, NEEDLE, human_size
from session import IMAGE_TRANSMIT, PtySession, SessionError, run_piped

REPO_ROOT = Path(__file__).resolve().parent.parent

# The §6 first-paint budget and one 60 Hz frame: the "before it slows down" line in the sweep.
FIRST_PAINT_BUDGET_MS = 200.0
KEY_BUDGET_MS = 16.0


@dataclass(frozen=True)
class Target:
    name: str
    argv: list[str]


@dataclass(frozen=True)
class Measurement:
    bench: str
    metric: str
    unit: str
    value: float | None
    note: str = ""


@dataclass
class Context:
    work: Path
    runs: int
    timeout: float
    quick: bool
    _sessions: int = field(default=0)

    def env(self) -> dict[str, str]:
        """Fresh state, cache and config dirs per process, so no run reads another's position or cache."""
        self._sessions += 1
        home = self.work / "xdg" / str(self._sessions)
        env = dict(os.environ)
        env["XDG_STATE_HOME"] = str(home / "state")
        # Checked just now: no run asks GitHub for a newer version (a build without the check ignores this).
        state = home / "state" / "scribe"
        state.mkdir(parents=True, exist_ok=True)
        (state / "update.json").write_text(json.dumps({"checked": int(time.time())}))
        env["XDG_CACHE_HOME"] = str(home / "cache")
        env["XDG_CONFIG_HOME"] = str(home / "config")
        env["SCRIBE_CLIPBOARD"] = "osc52"
        env.setdefault("TERM", "xterm-256color")
        return env

    def generated(self, source: Path, size: int) -> Path:
        dest = self.work / "files" / f"{source.stem}-{size}{source.suffix}"
        dest.parent.mkdir(parents=True, exist_ok=True)
        return fixtures.repeat_to_size(source, size, dest)

    def repo(self) -> Path:
        files = 500 if self.quick else 5000
        return fixtures.make_repo(self.work / f"repo-{files}", files=files, needle_files=40)


def ms(start: float, end: float) -> float:
    return (end - start) * 1000


def p95(values: list[float]) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, round(0.95 * (len(ordered) - 1)))]


def interactive(target: Target, ctx: Context, *args: str, graphics: bool = False) -> PtySession:
    return PtySession([*target.argv, *args, "--no-restore"], ctx.env(), graphics=graphics)


def key_latencies(session: PtySession, key: bytes, count: int, timeout: float) -> list[float]:
    """Milliseconds from each key press to the end of the frame it paints."""
    latencies = []
    for _ in range(count):
        offset, sent_at = session.send(key)
        latencies.append(ms(sent_at, session.frame_after(offset, timeout)))
    return latencies


# ---- benchmarks ----


def bench_startup(target: Target, ctx: Context) -> list[Measurement]:
    """Process floor: `scribe --version`, spawn to exit."""
    times = [run_piped([*target.argv, "--version"], ctx.env(), ctx.timeout).seconds * 1000 for _ in range(ctx.runs)]
    return [Measurement("startup", "--version", "ms", statistics.median(times))]


def bench_piped(target: Target, ctx: Context) -> list[Measurement]:
    """Piped render: the whole process, read + parse + layout + write, for a small and a large file."""
    large_size = 1 * MB if ctx.quick else 8 * MB
    cases = [("architecture.md", ARCHITECTURE), (f"markdown {human_size(large_size)}", ctx.generated(MARKDOWN_FILLER, large_size))]
    rows = []
    for label, path in cases:
        try:
            runs = [run_piped([*target.argv, "--width", "100", str(path)], ctx.env(), ctx.timeout) for _ in range(ctx.runs)]
        except SessionError as error:
            rows.append(Measurement("piped", f"{label}: render", "ms", None, f"stopped: {error}"))
            continue
        rows.append(Measurement("piped", f"{label}: render", "ms", statistics.median(r.seconds * 1000 for r in runs)))
        rows.append(Measurement("piped", f"{label}: peak RSS", "MB", max(r.peak_rss_bytes for r in runs) / MB))
    return rows


def bench_first_paint(target: Target, ctx: Context) -> list[Measurement]:
    """Launch to first frame in a terminal, and to the last frame of startup work."""
    paints, settles, rss = [], [], []
    for _ in range(ctx.runs):
        with interactive(target, ctx, str(ARCHITECTURE)) as session:
            paints.append(ms(session.started, session.frame_after(0, ctx.timeout)))
            settles.append(ms(session.started, session.settle(0, session.started, ctx.timeout)))
            rss.append(session.quit())
    return [
        Measurement("first-paint", "architecture.md: first frame", "ms", statistics.median(paints)),
        Measurement("first-paint", "architecture.md: settled", "ms", statistics.median(settles)),
        Measurement("first-paint", "architecture.md: peak RSS", "MB", max(rss) / MB),
    ]


def bench_highlight(target: Target, ctx: Context) -> list[Measurement]:
    """A code file: first frame, and the highlighted frame. The large one is coloured in chunks on the highlight thread."""
    cases = [("sample.ts 48 KB", CODE_SAMPLE), ("code 512 KB", ctx.generated(CODE_SAMPLE, 512 * KB))]
    rows = []
    for label, path in cases:
        paints, settles = [], []
        for _ in range(ctx.runs):
            with interactive(target, ctx, str(path)) as session:
                paints.append(ms(session.started, session.frame_after(0, ctx.timeout)))
                settles.append(ms(session.started, session.settle(0, session.started, ctx.timeout)))
                session.quit()
        rows.append(Measurement("highlight", f"{label}: first frame", "ms", statistics.median(paints)))
        rows.append(Measurement("highlight", f"{label}: settled", "ms", statistics.median(settles)))
    return rows


def bench_scroll(target: Target, ctx: Context) -> list[Measurement]:
    """Key to frame on a large markdown file: j, then G and g across the whole file."""
    size = 1 * MB if ctx.quick else 4 * MB
    label = f"markdown {human_size(size)}"
    path = ctx.generated(MARKDOWN_FILLER, size)
    with interactive(target, ctx, str(path)) as session:
        session.settle(0, session.started, ctx.timeout)
        lines = key_latencies(session, b"j", 30, ctx.timeout)
        ends = key_latencies(session, b"G", 1, ctx.timeout) + key_latencies(session, b"g", 1, ctx.timeout)
        session.quit()
    return [
        Measurement("scroll", f"{label}: j median", "ms", statistics.median(lines)),
        Measurement("scroll", f"{label}: j p95", "ms", p95(lines)),
        Measurement("scroll", f"{label}: G then g, slower", "ms", max(ends)),
    ]


def bench_search(target: Target, ctx: Context) -> list[Measurement]:
    """Document search: Enter on `/needle` to the settled frame, in a large file with a match per copy."""
    size = 1 * MB if ctx.quick else 4 * MB
    path = ctx.generated(MARKDOWN_FILLER, size)
    times = []
    for _ in range(ctx.runs):
        with interactive(target, ctx, str(path)) as session:
            session.settle(0, session.started, ctx.timeout)
            session.send(b"/" + NEEDLE.encode())
            session.pause(0.3)
            offset, sent_at = session.send(b"\r")
            times.append(ms(sent_at, session.settle(offset, sent_at, ctx.timeout)))
            session.quit()
    return [Measurement("search", f"markdown {human_size(size)}: / to results", "ms", statistics.median(times))]


def bench_reload(target: Target, ctx: Context) -> list[Measurement]:
    """Live reload: an append on disk to the frame showing it, in follow mode. Includes the watcher's debounce."""
    path = ctx.work / "reload.md"
    shutil.copy(ARCHITECTURE, path)
    times = []
    with interactive(target, ctx, str(path)) as session:
        session.settle(0, session.started, ctx.timeout)
        offset, sent_at = session.send(b"F")
        session.settle(offset, sent_at, ctx.timeout)
        for index in range(ctx.runs):
            marker = f"RELOADMARK{index:03d}"
            offset = session.mark()
            written_at = time.monotonic()
            with path.open("a") as out:
                out.write(f"\n\n{marker} appended.\n")
            times.append(ms(written_at, session.wait_for(marker.encode(), offset, ctx.timeout)))
            session.pause(0.4)
        session.quit()
    return [Measurement("reload", "architecture.md: append to frame", "ms", statistics.median(times))]


def bench_explorer(target: Target, ctx: Context) -> list[Measurement]:
    """Browse a generated git repo: first frame, listing settled, and content search (both implementations run `git grep`)."""
    repo = ctx.repo()
    label = f"repo of {500 if ctx.quick else 5000} files"
    paints, settles, greps, rss = [], [], [], []
    for _ in range(ctx.runs):
        with interactive(target, ctx, str(repo)) as session:
            paints.append(ms(session.started, session.frame_after(0, ctx.timeout)))
            settles.append(ms(session.started, session.settle(0, session.started, ctx.timeout)))
            offset, sent_at = session.send(b"s")
            session.settle(offset, sent_at, ctx.timeout)
            # Enter with the text searches at once, without the as-you-type pause.
            offset, sent_at = session.send(NEEDLE.encode() + b"\r")
            greps.append(ms(sent_at, session.settle(offset, sent_at, ctx.timeout)))
            rss.append(session.quit())
    return [
        Measurement("explorer", f"{label}: first frame", "ms", statistics.median(paints)),
        Measurement("explorer", f"{label}: settled", "ms", statistics.median(settles)),
        Measurement("explorer", f"{label}: content search", "ms", statistics.median(greps)),
        Measurement("explorer", f"{label}: peak RSS", "MB", max(rss) / MB),
    ]


def bench_diagram(target: Target, ctx: Context) -> list[Measurement]:
    """Uncached diagram: the probe answered as a Kitty terminal to the first image sent.

    architecture.md opens on a C4 diagram (mermaid-rs-renderer); flowchart.md on a flowchart,
    whose first render also starts beautiful-mermaid's JavaScript engine in the worker.
    """
    rows = []
    for path in (ARCHITECTURE, FLOWCHART):
        times = []
        for _ in range(ctx.runs):
            with interactive(target, ctx, str(path), "--no-cache", graphics=True) as session:
                sent = session.wait_for(IMAGE_TRANSMIT, 0, ctx.timeout)
                if session.probe_answered_at is None:
                    raise SessionError("an image was sent before the probe was answered")
                times.append(ms(session.probe_answered_at, sent))
                session.quit()
        label = f"{path.name}: probe answer to first image"
        rows.append(Measurement("diagram", label, "ms", statistics.median(times)))
    return rows


def bench_sweep(target: Target, ctx: Context) -> list[Measurement]:
    """Doubling file sizes until a size times out: first frame, settled, j p95, peak RSS, one run each.

    "Largest within budget" is the biggest size whose first frame is under 200 ms (§6) and
    whose j p95 is under 16 ms (one 60 Hz frame): where the binary starts to slow down.
    """
    top = 4 * MB if ctx.quick else 64 * MB
    sizes = []
    size = 64 * KB
    while size <= top:
        sizes.append(size)
        size *= 2
    rows = []
    for kind, source in (("markdown", MARKDOWN_FILLER), ("code", CODE_SAMPLE)):
        largest_within: int | None = None
        for size in sizes:
            path = ctx.generated(source, size)
            label = f"{kind} {human_size(size)}"
            try:
                with interactive(target, ctx, str(path)) as session:
                    paint = ms(session.started, session.frame_after(0, ctx.timeout))
                    settled = ms(session.started, session.settle(0, session.started, ctx.timeout))
                    keys = key_latencies(session, b"j", 10, ctx.timeout)
                    rss = session.quit()
            except SessionError as error:
                rows.append(Measurement("sweep", f"{label}: first frame", "ms", None, f"stopped: {error}"))
                break
            rows.append(Measurement("sweep", f"{label}: first frame", "ms", paint))
            rows.append(Measurement("sweep", f"{label}: settled", "ms", settled))
            rows.append(Measurement("sweep", f"{label}: j p95", "ms", p95(keys)))
            rows.append(Measurement("sweep", f"{label}: peak RSS", "MB", rss / MB))
            if paint <= FIRST_PAINT_BUDGET_MS and p95(keys) <= KEY_BUDGET_MS:
                largest_within = size
        value = largest_within / KB if largest_within is not None else None
        note = "" if largest_within is not None else "none of the sizes"
        rows.append(Measurement("sweep", f"{kind}: largest within budget", "KB", value, note))
    return rows


BENCHMARKS: dict[str, Callable[[Target, Context], list[Measurement]]] = {
    "startup": bench_startup,
    "piped": bench_piped,
    "first-paint": bench_first_paint,
    "highlight": bench_highlight,
    "scroll": bench_scroll,
    "search": bench_search,
    "reload": bench_reload,
    "explorer": bench_explorer,
    "diagram": bench_diagram,
    "sweep": bench_sweep,
}


# ---- running and reporting ----


def parse_target(spec: str) -> Target:
    name, sep, command = spec.partition("=")
    if not sep or not name or not command:
        raise argparse.ArgumentTypeError(f"expected NAME=COMMAND, got {spec!r}")
    return Target(name, shlex.split(command))


def run_bench(name: str, target: Target, ctx: Context) -> list[Measurement]:
    print(f"  {target.name}: {name} ...", file=sys.stderr, flush=True)
    started = time.monotonic()
    try:
        rows = BENCHMARKS[name](target, ctx)
    except SessionError as error:
        print(f"  {target.name}: {name} failed: {error}", file=sys.stderr)
        return [Measurement(name, "(failed)", "", None, str(error))]
    print(f"  {target.name}: {name} done in {time.monotonic() - started:.1f} s", file=sys.stderr)
    return rows


def format_value(value: float | None) -> str:
    if value is None:
        return "—"
    if value >= 100:
        return f"{value:.0f}"
    return f"{value:.1f}"


def table(targets: list[Target], results: dict[str, list[Measurement]]) -> str:
    """One row per metric, one column per target; with two targets, how many times the first the second takes."""
    keys: list[tuple[str, str, str]] = []
    values: dict[tuple[str, str], dict[str, Measurement]] = {}
    for target in targets:
        for m in results[target.name]:
            key = (m.bench, m.metric)
            if key not in values:
                keys.append((m.bench, m.metric, m.unit))
                values[key] = {}
            values[key][target.name] = m
    header = ["bench", "metric", "unit", *(t.name for t in targets)]
    compare = len(targets) == 2
    if compare:
        header.append(f"{targets[0].name} ÷ {targets[1].name}")
    lines = ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
    for bench, metric, unit in keys:
        row = values[(bench, metric)]
        cells = [bench, metric, unit]
        for target in targets:
            m = row.get(target.name)
            cells.append(format_value(m.value if m else None) + (f" ({m.note})" if m and m.note else ""))
        if compare:
            first = row.get(targets[0].name)
            second = row.get(targets[1].name)
            if first and second and first.value and second.value:
                cells.append(f"{first.value / second.value:.1f}×")
            else:
                cells.append("—")
        lines.append("| " + " | ".join(cells) + " |")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--target", type=parse_target, action="append", required=True, help="NAME=COMMAND, repeatable")
    parser.add_argument("--only", help="comma-separated benchmark names (default: all)")
    parser.add_argument("--runs", type=int, default=5, help="runs per timed case (default 5; --quick 2)")
    parser.add_argument("--timeout", type=float, default=30.0, help="seconds any one wait may take (default 30)")
    parser.add_argument("--quick", action="store_true", help="smaller files and repo, 2 runs: a check that the suite runs")
    parser.add_argument("--json", type=Path, help="also write the results here")
    parser.add_argument("--keep", action="store_true", help="keep the generated files (their folder is printed)")
    args = parser.parse_args()

    names = list(BENCHMARKS) if not args.only else [n.strip() for n in args.only.split(",")]
    unknown = [n for n in names if n not in BENCHMARKS]
    if unknown:
        parser.error(f"unknown benchmark {', '.join(unknown)}; known: {', '.join(BENCHMARKS)}")
    runs = 2 if args.quick and args.runs == 5 else args.runs

    os.chdir(REPO_ROOT)
    work = Path(tempfile.mkdtemp(prefix="scribe-bench-"))
    ctx = Context(work=work, runs=runs, timeout=args.timeout, quick=args.quick)
    results: dict[str, list[Measurement]] = {target.name: [] for target in args.target}
    try:
        # Every target runs each benchmark before the next one starts, so load that drifts
        # during a long run skews all targets alike rather than one of them.
        for name in names:
            for target in args.target:
                results[target.name] += run_bench(name, target, ctx)
    finally:
        if args.keep:
            print(f"generated files kept in {work}", file=sys.stderr)
        else:
            shutil.rmtree(work)

    print(table(args.target, results))
    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        report = {
            "date": time.strftime("%Y-%m-%d %H:%M"),
            "machine": f"{platform.system()} {platform.machine()} {platform.processor()}",
            "quick": args.quick,
            "runs": runs,
            "targets": {t.name: shlex.join(t.argv) for t in args.target},
            "results": {name: [asdict(m) for m in rows] for name, rows in results.items()},
        }
        args.json.write_text(json.dumps(report, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
