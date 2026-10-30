#!/bin/sh
# Run the pseudo-terminal smoke test (test/tui-smoke.py) from the repo root, in a venv with pyte.
#   SCRIBE_CMD='target/release/scribe' test/smoke.sh       the command under test (default: target/debug/scribe)
#   SMOKE_SECTIONS=viewer,reload test/smoke.sh             only these sections (default: all)
set -eu
# an optional FILE.md is given relative to the caller's directory: make it absolute before the cd
if [ $# -gt 0 ]; then
  set -- "$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
fi
cd "$(dirname "$0")/.."
venv=target/smoke-venv
# A venv half-restored by a build cache (CI keeps target/) has python but no pip: start over.
if ! "$venv/bin/python" -m pip --version >/dev/null 2>&1; then
  rm -rf "$venv"
  python3 -m venv "$venv"
fi
if ! "$venv/bin/python" -c 'import pyte' 2>/dev/null; then
  "$venv/bin/python" -m pip install --quiet -r test/requirements.txt
fi
exec "$venv/bin/python" test/tui-smoke.py "$@"
