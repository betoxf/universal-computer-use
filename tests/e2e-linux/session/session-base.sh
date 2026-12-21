#!/usr/bin/env bash
# Shared session-base validation and display lock for the private-session wrappers.
# Sourced by private-session.sh and private-mutter-shell.sh; sets no shell options.

AD_SESSION_BASE_PY=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/../runner/session_base.py
AD_SESSION_BASE=
AD_SESSION_LOCK_DIR=
AD_SESSION_LOCK_PID=

ad_session_base() {
  local base
  base=${AGENT_DESKTOP_SESSION_BASE:-${XDG_RUNTIME_DIR:+$XDG_RUNTIME_DIR/agent-desktop-sessions}}
  printf '%s\n' "${base:-/tmp/agent-desktop-sessions-$(id -u)}"
}

ad_session_ensure_base() {
  local base=${1:-} resolved=
  if ! command -v python3 >/dev/null 2>&1; then
    printf 'ad-session: python3 is required to validate the session base\n' >&2
    return 1
  fi
  resolved=$(python3 -I "$AD_SESSION_BASE_PY" ensure-base "$base") || return 1
  if [ -z "$resolved" ]; then
    printf 'ad-session: the session base did not resolve: %s\n' "$base" >&2
    return 1
  fi
  AD_SESSION_BASE=$resolved
  AGENT_DESKTOP_SESSION_BASE=$resolved
  export AGENT_DESKTOP_SESSION_BASE
}

ad_session_exited() {
  local pid=${1:-} stat=
  kill -0 "$pid" 2>/dev/null || return 0
  stat=$(cat "/proc/$pid/stat" 2>/dev/null) || return 0
  stat=${stat##*) }
  case "$stat" in Z*) return 0 ;; esac
  return 1
}

ad_session_wait_exit() {
  local pid=${1:-} attempts=${2:-40} poll=${3:-0.05}
  for _ in $(seq 1 "$attempts"); do
    if ad_session_exited "$pid"; then return 0; fi
    sleep "$poll"
  done
  return 1
}

ad_session_reap() {
  local pid=${1:-}
  [ -n "$pid" ] || return 0
  if ! ad_session_wait_exit "$pid" 40 0.05; then
    kill -TERM "$pid" 2>/dev/null || true
    if ! ad_session_wait_exit "$pid" 40 0.05; then
      kill -KILL "$pid" 2>/dev/null || true
    fi
  fi
  wait "$pid" 2>/dev/null || true
}

ad_session_wait_ready() {
  local attempts=${AD_SESSION_LOCK_ATTEMPTS:-200} poll=${AD_SESSION_LOCK_POLL:-0.05}
  for _ in $(seq 1 "$attempts"); do
    if ad_session_exited "$AD_SESSION_LOCK_PID"; then
      wait "$AD_SESSION_LOCK_PID" 2>/dev/null || true
      AD_SESSION_LOCK_PID=
      return 1
    fi
    if [ -s "$AD_SESSION_LOCK_DIR/ready" ] && ! ad_session_exited "$AD_SESSION_LOCK_PID"; then
      return 0
    fi
    sleep "$poll"
  done
  return 1
}

ad_session_lock() {
  local base=${1:-} rt=${2:-} lifetime=
  ad_session_ensure_base "$base" || return 1
  if [ ! -d "$rt" ]; then
    printf 'ad-session: the session runtime directory is missing: %s\n' "$rt" >&2
    return 1
  fi
  AD_SESSION_LOCK_DIR=$(mktemp -d "$rt/display-lock.XXXXXX") || {
    printf 'ad-session: cannot create the display lock directory under %s\n' "$rt" >&2
    return 1
  }
  chmod 700 "$AD_SESSION_LOCK_DIR"
  lifetime=$AD_SESSION_LOCK_DIR/lifetime
  if ! mkfifo -m 600 "$lifetime"; then
    printf 'ad-session: cannot create the display lock pipe under %s\n' "$rt" >&2
    rm -rf -- "$AD_SESSION_LOCK_DIR"
    AD_SESSION_LOCK_DIR=
    return 1
  fi
  exec 9<>"$lifetime" || {
    printf 'ad-session: cannot open the display lock pipe under %s\n' "$rt" >&2
    rm -rf -- "$AD_SESSION_LOCK_DIR"
    AD_SESSION_LOCK_DIR=
    return 1
  }
  python3 -I "$AD_SESSION_BASE_PY" hold-lock "$AD_SESSION_BASE" "$AD_SESSION_LOCK_DIR/ready" \
    < "$lifetime" 9>&- &
  AD_SESSION_LOCK_PID=$!
  if ! ad_session_wait_ready; then
    printf 'ad-session: the display lock was not acquired\n' >&2
    exec 9>&-
    ad_session_reap "${AD_SESSION_LOCK_PID:-}"
    AD_SESSION_LOCK_PID=
    rm -rf -- "$AD_SESSION_LOCK_DIR"
    AD_SESSION_LOCK_DIR=
    return 1
  fi
}

ad_session_unlock() {
  local pid=${AD_SESSION_LOCK_PID:-}
  [ -n "$pid" ] || return 0
  exec 9>&-
  ad_session_reap "$pid"
  AD_SESSION_LOCK_PID=
  rm -rf -- "${AD_SESSION_LOCK_DIR:-}"
  AD_SESSION_LOCK_DIR=
}
