#!/usr/bin/env bash
# Proves the Wayland backend feature gate fails when a system backend feature is on.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
gate="$here/check-wayland-backend-features.sh"

clean='wayland-backend v0.3.17
└── feature "default"
wayland-sys v0.31.11
└── feature "default"'
for feature in client dlopen system client_system server_system libwayland_client; do
  if printf '%s\n%s\n' "$clean" "wayland-backend feature \"$feature\"" | bash "$gate" --stdin >/dev/null; then
    echo "FAIL: the gate passed with feature $feature on" >&2
    exit 1
  fi
done
printf '%s\n' "$clean" | bash "$gate" --stdin >/dev/null || { echo "FAIL: the gate failed a clean tree" >&2; exit 1; }
echo "OK: the Wayland backend feature gate fails each system feature and passes a clean tree"
