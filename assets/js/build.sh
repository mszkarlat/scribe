#!/bin/sh
# Rebuilds beautiful-mermaid.js, the one-file bundle the diagram worker runs in QuickJS
# (src/diagram/beautiful.rs), and copies each bundled package's licence next to it.
# Needs Node and npm. Bump the versions here, run it, then check the diagrams in HOW-IT-WORKS.md.
set -eu

BEAUTIFUL_MERMAID=1.1.3
ESBUILD=0.25.10

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cd "$work"
npm init -y >/dev/null
npm install --ignore-scripts --no-audit --no-fund \
    "beautiful-mermaid@$BEAUTIFUL_MERMAID" "esbuild@$ESBUILD" >/dev/null

cat >entry.mjs <<'EOF'
import { renderMermaidSVG } from 'beautiful-mermaid';
globalThis.renderMermaidSVG = renderMermaidSVG;
EOF

node_modules/.bin/esbuild entry.mjs --bundle --format=iife --platform=neutral \
    --main-fields=module,main --minify --legal-comments=eof \
    --outfile="$here/beautiful-mermaid.js"

cp node_modules/beautiful-mermaid/LICENSE "$here/beautiful-mermaid-LICENSE.txt"
cp node_modules/elkjs/LICENSE.md "$here/elkjs-LICENSE.txt"
cp node_modules/entities/LICENSE "$here/entities-LICENSE.txt"
