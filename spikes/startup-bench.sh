#!/bin/sh
# Spike B: time-to-first-paint on the example-project architecture file (or any file given).
# Prints per-run timings from `scribe --timing`; the budget is 200 ms to first paint.
FILE=${1:-test/fixtures/architecture.md}
cd "$(dirname "$0")/.." || exit 1
npm run build >/dev/null 2>&1 || exit 1
for i in 1 2 3 4 5; do
  echo "run $i"
  node bin/scribe.js "$FILE" --timing >/dev/null
done
