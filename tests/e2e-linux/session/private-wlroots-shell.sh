#!/usr/bin/env bash
# Runs a command against a private headless wlroots compositor session.
# Usage: tests/e2e-linux/session/private-session.sh -- tests/e2e-linux/session/private-wlroots-shell.sh [--] command [args...]
# The compositor starts inside the private session's runtime dir with the headless backend, one
# 1280x800 output and one virtual keyboard held by tests/e2e-linux/session/private-wlroots-keyboard.py (a session with
# no keyboard gives no window focus, so no frame is ever active). A compositor is kept only once its control socket answers
# an output query three times in a row and its Wayland socket advertises wl_output and the
# xdg-output manager; one that fails the gate is killed by its process group and started again.
# WAYLAND_DISPLAY names the compositor's socket for the command; the command is not run otherwise.
set -euo pipefail

[ -n "${AGENT_DESKTOP_PRIVATE_SESSION:-}" ] || {
  echo "private-wlroots-shell: run it through tests/e2e-linux/session/private-session.sh" >&2
  exit 2
}
[ "${1:-}" = "--" ] && shift
[ $# -gt 0 ] || { echo "usage: private-wlroots-shell.sh [--] command [args...]" >&2; exit 2; }

rt=$XDG_RUNTIME_DIR
attempts=8
health_reads=3
required_globals=(wl_output zxdg_output_manager_v1)
compositor_pid=
keyboard_pid=
socket=
control=
here=$(cd "$(dirname "$0")" && pwd)

sockets() { find "$rt" -maxdepth 1 -name 'wayland-*' ! -name '*.lock' -printf '%f\n' | sort; }

stop_compositor() {
  if [ -n "$keyboard_pid" ]; then
    kill "$keyboard_pid" 2>/dev/null || true
    wait "$keyboard_pid" 2>/dev/null || true
    keyboard_pid=
  fi
  if [ -n "$compositor_pid" ]; then
    kill -KILL -- "-$compositor_pid" 2>/dev/null || true
    wait "$compositor_pid" 2>/dev/null || true
    compositor_pid=
    sleep 1
  fi
}
trap stop_compositor EXIT

healthy() {
  local read globals
  for read in $(seq 1 "$health_reads"); do
    timeout 5 swaymsg -s "$control" -t get_outputs -r | grep -q '"name"' || return 1
    sleep 0.2
  done
  globals=$(WAYLAND_DISPLAY=$socket timeout 5 wayland-info 2>/dev/null) || return 1
  for name in "${required_globals[@]}"; do
    grep -q "interface: '$name'" <<<"$globals" || return 1
  done
}

start_compositor() {
  local before
  find "$rt" -maxdepth 1 \( -name 'wayland-*' -o -name 'sway-ipc.*' \) -exec rm -f -- {} +
  printf 'output HEADLESS-1 resolution 1280x800 position 0 0\n' > "$rt/wlroots.conf"
  before=$(sockets)
  socket=
  control=
  setsid env -u DISPLAY WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
    sway --unsupported-gpu -c "$rt/wlroots.conf" \
    > "$AGENT_DESKTOP_PRIVATE_SESSION/wlroots.log" 2>&1 < /dev/null &
  compositor_pid=$!
  for _ in $(seq 1 100); do
    socket=$(comm -13 <(printf '%s\n' "$before") <(sockets) | head -n 1)
    control=$(find "$rt" -maxdepth 1 -name 'sway-ipc.*' | head -n 1)
    [ -n "$socket" ] && [ -n "$control" ] && return 0
    sleep 0.2
  done
  return 1
}

for _ in $(seq 1 "$attempts"); do
  if start_compositor && healthy; then
    export WAYLAND_DISPLAY=$socket
    python3 "$here/private-wlroots-keyboard.py" > "$AGENT_DESKTOP_PRIVATE_SESSION/keyboard.log" 2>&1 < /dev/null &
    keyboard_pid=$!
    for _ in $(seq 1 50); do grep -q ready "$AGENT_DESKTOP_PRIVATE_SESSION/keyboard.log" && break; sleep 0.1; done
    grep -q ready "$AGENT_DESKTOP_PRIVATE_SESSION/keyboard.log" || { stop_compositor; continue; }
    "$@"
    exit $?
  fi
  stop_compositor
done
echo "private-wlroots-shell: no healthy compositor after $attempts starts" >&2
exit 1
