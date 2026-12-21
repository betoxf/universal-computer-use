#!/usr/bin/env bash
# Fails when a system Wayland backend feature is enabled anywhere in the Linux crate's graph.
# The wayland-sys crate is in the graph on the pure-Rust backend too, so the gate reads features,
# not crate names: client, server, dlopen, system, client_system, server_system and libwayland_*
# must all stay off for wayland-sys, wayland-backend and wayland-client.
# Usage: scripts/check-wayland-backend-features.sh            (reads cargo tree)
#        scripts/check-wayland-backend-features.sh --stdin    (reads the tree text on stdin)
set -euo pipefail

pattern='(wayland-sys|wayland-backend|wayland-client) feature "(client|server|dlopen|system|client_system|server_system|libwayland[a-z_0-9]*)"'

tree() {
  if [ "${1:-}" = "--stdin" ]; then
    cat
    return
  fi
  local crate
  for crate in wayland-sys wayland-backend; do
    cargo tree --locked -p agent-desktop-linux -e features -i "$crate"
  done
}

hits=$(tree "${1:-}" | grep -c -E "$pattern" || true)
echo "system-backend feature hits: $hits"
[ "$hits" = 0 ]
