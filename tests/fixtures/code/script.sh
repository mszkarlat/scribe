#!/usr/bin/env bash
set -euo pipefail

# ==============================================================================
# CONFIGURATION: these comments must not become headings
# ==============================================================================

PACKAGES=(
    git
    curl
)

install() {
	local name="$1"   # a tab before this line
	echo "installing ${name}..." && sudo apt-get install -y "$name"
}

for p in "${PACKAGES[@]}"; do install "$p"; done
