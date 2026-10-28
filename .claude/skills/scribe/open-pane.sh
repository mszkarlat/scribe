#!/usr/bin/env bash
# Open scribe on one file or folder in a new herdr pane to the right of the calling pane.
# --diff opens a folder straight in scribe's d view (the files changed against git's HEAD).
# The pane closes when scribe quits. Focus stays in the calling pane.
set -euo pipefail

usage="usage: open-pane.sh [--diff] FILE_OR_FOLDER"

diff_flag=""
if [[ "${1:-}" == "--diff" ]]; then
  diff_flag="--diff "
  shift
fi

if [[ $# -ne 1 ]]; then
  echo "$usage" >&2
  exit 2
fi

target="$1"

if [[ ! -e "$target" ]]; then
  echo "open-pane.sh: no such file or folder: $target" >&2
  exit 1
fi

if [[ -z "${HERDR_PANE_ID:-}" ]]; then
  echo "open-pane.sh: not running inside herdr (HERDR_PANE_ID is unset); run: scribe $target" >&2
  exit 1
fi

for tool in herdr scribe jq; do
  if ! command -v "$tool" >/dev/null; then
    echo "open-pane.sh: $tool is not on PATH" >&2
    exit 1
  fi
done

split_json="$(herdr pane split --current --direction right --cwd "$PWD" --no-focus)"
pane_id="$(jq -r '.result.pane.pane_id' <<<"$split_json")"

if [[ -z "$pane_id" || "$pane_id" == "null" ]]; then
  echo "open-pane.sh: herdr did not return a pane id: $split_json" >&2
  exit 1
fi

# The pane's shell runs this line; %q quotes the path for it. `exit` closes the pane when scribe quits.
printf -v command 'scribe %s-- %q; exit' "$diff_flag" "$target"
herdr pane run "$pane_id" "$command" >/dev/null

echo "scribe ${diff_flag}opened in herdr pane $pane_id: $target"
