"""Benchmark inputs: the test fixtures, a TypeScript sample, and files generated to a size.

Generated files repeat flat content (whole copies of a README or a TypeScript file), so a
large file measures reading and rendering at scale, not a parser's worst case on deep nesting.
"""
from __future__ import annotations

import subprocess
from pathlib import Path

TEST_FIXTURES = Path(__file__).resolve().parents[1] / "tests" / "fixtures"
ARCHITECTURE = TEST_FIXTURES / "architecture.md"  # three mermaid diagrams: the first-paint file
MARKDOWN_FILLER = TEST_FIXTURES / "readme-sample.md"  # a README: headings, lists, tables, code fences
CODE_SAMPLE = Path(__file__).resolve().parent / "fixtures" / "sample.ts"  # 48 KB TypeScript
FLOWCHART = Path(__file__).resolve().parent / "fixtures" / "flowchart.md"  # one flowchart: drawn by beautiful-mermaid

# The word every search looks for; planted once per repeated copy, and in some repo files.
NEEDLE = "scribeneedle"

KB = 1024
MB = 1024 * KB


def human_size(size: int) -> str:
    if size >= MB:
        return f"{size // MB} MB"
    return f"{size // KB} KB"


def repeat_to_size(source: Path, size: int, dest: Path) -> Path:
    """Write copies of `source` until `dest` holds at least `size` bytes; each copy carries the needle."""
    if dest.exists():
        return dest
    body = source.read_text()
    if source.suffix == ".md":
        marker = f"\n\nCopy {{index}} ends here: {NEEDLE}.\n\n"
    else:
        marker = f"\n// copy {{index}} ends here: {NEEDLE}\n"
    written = 0
    index = 0
    with dest.open("w") as out:
        while written < size:
            chunk = body + marker.format(index=index)
            out.write(chunk)
            written += len(chunk.encode())
            index += 1
    return dest


def make_repo(dest: Path, files: int, needle_files: int) -> Path:
    """A committed git repo of `files` TypeScript files in folders of 100; the first `needle_files` hold the needle."""
    if dest.exists():
        return dest
    for index in range(files):
        folder = dest / f"pkg{index // 100:03d}"
        folder.mkdir(parents=True, exist_ok=True)
        lines = [f"export const value{index}_{line} = {line}; // line {line} of module {index}" for line in range(60)]
        if index < needle_files:
            lines.insert(30, f"// {NEEDLE} in module {index}")
        (folder / f"mod{index:05d}.ts").write_text("\n".join(lines) + "\n")
    (dest / "README.md").write_text(MARKDOWN_FILLER.read_text())
    git = ["git", "-C", str(dest), "-c", "user.name=bench", "-c", "user.email=bench@example.invalid"]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "add", "-A"], check=True)
    subprocess.run([*git, "commit", "-q", "-m", "bench repo"], check=True)
    return dest
