#!/bin/sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d /tmp/adgc.XXXXXX)
vm=$tmp/box/vm
build=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
peer_pid=
agent_pid=
watcher_pid=
cleanup() {
  kill $peer_pid $agent_pid $watcher_pid 2>/dev/null || true
  # chmod -RN opens the test FIFO on macOS and waits for a writer.
  rm -f "$tmp/fifo/Library/Application Support/agent-desktop-guest/key"
  chmod -RN "$tmp" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup 0
trap 'exit 1' 1 2 3 15
mkdir -p "$vm" "$tmp/guest" "$tmp/other" "$tmp/share/builds/$build"
: > "$tmp/out"
: > "$tmp/err"

fail() {
  printf 'FAIL: %s\n%s\n' "$1" "$(cat "$tmp/out" "$tmp/err" | head -c 2000)" >&2
  exit 1
}

xcrun swiftc -Onone "$here/vmhost.swift" -o "$tmp/vmhost" 2> "$tmp/err" || fail 'the VM host did not compile'
xcrun swiftc -Onone -D GUEST_AGENT_TEST "$here/guestagent.swift" -o "$tmp/agent" 2> "$tmp/err" || fail 'the guest agent did not compile'

# A process on the agent's port. "impostor" replays a proof the real agent gave for another nonce; every other
# scenario relays the real agent's proof for this nonce and then answers one request itself.
cat > "$tmp/guest.py" <<'PY'
import select, socket, struct, sys
path, scenario, agent, record = sys.argv[1:5]
def frame(kind, payload=b""):
    return bytes([kind]) + struct.pack(">I", len(payload)) + payload
replies = {
    "oversized": bytes([1]) + struct.pack(">I", 65537) + b"x" * 65537,
    "unknown-kind": frame(9),
    "truncated": bytes([1]) + struct.pack(">I", 10) + b"abc",
    "complete": frame(1, b"ran\n") + frame(3, struct.pack(">I", 0)),
    "status-extra": frame(1, b'{"accessibility":true,"agent":1,"evil":"<x>"}\n') + frame(3, struct.pack(">I", 0)),
}
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(path)
server.listen(1)
open(path + ".ready", "w").close()
readable, _, _ = select.select([server], [], [], 10)
if not readable:
    sys.exit(1)
conn, _ = server.accept()
nonce = conn.recv(32, socket.MSG_WAITALL)
real = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
real.connect(agent)
real.sendall(bytes(32) if scenario == "impostor" else nonce)
conn.sendall(real.recv(96, socket.MSG_WAITALL))
if scenario == "impostor":
    conn.settimeout(1)
    try:
        open(record, "wb").write(conn.recv(4096))
    except OSError:
        open(record, "wb").close()
else:
    header = conn.recv(4, socket.MSG_WAITALL)
    if len(header) == 4:
        conn.recv(struct.unpack(">I", header)[0], socket.MSG_WAITALL)
        conn.sendall(replies[scenario])
conn.close()
PY

# A listener that records only that somebody connected. It answers nothing, so it can never be mistaken for the
# agent, and it stays up until it is stopped. Shutdown drains whatever the kernel already queued with a nonblocking
# accept, so a client that opened the channel at any point during its run is caught without racing the scheduler.
# Exit 2 means a connection was accepted, a `.clean` marker and exit 0 mean none ever came.
cat > "$tmp/watch.py" <<'PY'
import select, signal, socket, sys
path, marker = sys.argv[1:3]
stop = []
signal.signal(signal.SIGTERM, lambda *_: stop.append(True))
signal.signal(signal.SIGINT, lambda *_: stop.append(True))
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(path)
server.listen(1)
server.setblocking(False)
open(path + ".ready", "w").close()

def drain():
    try:
        conn, _ = server.accept()
    except BlockingIOError:
        return False
    conn.close()
    open(marker, "w").close()
    return True

while not stop:
    select.select([server], [], [], 0.05)
    if drain():
        sys.exit(2)
if drain():
    sys.exit(2)
open(path + ".clean", "w").close()
PY

wait_for() {
  tries=0
  while [ ! -e "$1" ]; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] || fail "$1 never appeared"
    sleep 0.1
  done
}

stop() {
  [ -n "$1" ] || return 0
  kill "$1" 2>/dev/null || true
  wait "$1" 2>/dev/null || true
}

# agent <socket> <guest directory> [NAME=VALUE...]: starts the real guest agent, built for tests, on a socket file.
agent() {
  stop "$agent_pid"
  rm -f "$vm/$1"
  agent_socket=$1
  agent_guest=$2
  shift 2
  (cd "$vm" && exec env GUEST_TEST_SOCKET="$agent_socket" GUEST_TEST_SHARE="$tmp/share" GUEST_TEST_HOME="$agent_guest" "$@" "$tmp/agent" 2>> "$tmp/agent.log") &
  agent_pid=$!
  wait_for "$vm/$agent_socket"
}

# scripted_guest <scenario>: puts the scripted process behind the sandbox's control socket.
scripted_guest() {
  stop "$peer_pid"
  rm -f "$vm/vmhost.sock" "$vm/vmhost.sock.ready" "$tmp/received"
  (cd "$vm" && exec python3 "$tmp/guest.py" vmhost.sock "$1" agent.sock "$tmp/received" 2> /dev/null) &
  peer_pid=$!
  wait_for "$vm/vmhost.sock.ready"
}

# negative_listen: a listener that records any connection and nothing else.
negative_listen() {
  stop "$peer_pid"
  rm -f "$vm/vmhost.sock" "$vm/vmhost.sock.ready" "$vm/vmhost.sock.clean" "$tmp/accepted"
  (cd "$vm" && exec python3 "$tmp/watch.py" vmhost.sock "$tmp/accepted" 2> /dev/null) &
  watcher_pid=$!
  wait_for "$vm/vmhost.sock.ready"
}

# no_connection <label>: stops the listener after the client ran and fails unless it shut down cleanly having
# accepted nothing. A watcher that crashed after `.ready` cannot pass silently, and one that ignores SIGTERM is
# killed and fails the test.
no_connection() {
  ( sleep 5; kill -KILL "$watcher_pid" 2>/dev/null || true ) > /dev/null 2>&1 &
  hang_guard=$!
  kill -TERM "$watcher_pid" 2>/dev/null || true
  watcher_status=0
  wait "$watcher_pid" 2>/dev/null || watcher_status=$?
  watcher_pid=
  kill "$hang_guard" 2>/dev/null || true
  wait "$hang_guard" 2>/dev/null || true
  [ ! -e "$tmp/accepted" ] || fail "$1: the guest agent connection was opened"
  [ "$watcher_status" = 0 ] || fail "$1: the listener exited $watcher_status, so its verdict is unusable"
  [ -e "$vm/vmhost.sock.clean" ] || fail "$1: the listener did not report a clean shutdown"
}

# call <vmhost arguments>: runs the real VM host client and keeps its exit status, stdout and stderr.
call() {
  status=0
  "$tmp/vmhost" "$@" > "$tmp/out" 2> "$tmp/err" || status=$?
}

refused() {
  [ "$status" = 125 ] && grep -q '"code":"ACTION_FAILED"' "$tmp/out" || fail "$1: exit $status without a provider failure"
  [ "$(wc -l < "$tmp/out" | tr -d ' ')" = 1 ] && [ "$(wc -c < "$tmp/out" | tr -d ' ')" -lt 1024 ] || fail "$1: guest bytes reached stdout beside the failure"
}

agent agent.sock "$tmp/guest"
guest_key=$(GUEST_TEST_HOME=$tmp/guest "$tmp/agent" --print-key)
other_key=$(GUEST_TEST_HOME=$tmp/other "$tmp/agent" --print-key)
[ "${#guest_key}" -eq 64 ] || fail "the guest agent printed a key that is not 64 characters: [$guest_key]"
case $guest_key in *[!0-9a-f]*) fail "the guest agent printed a key that is not lowercase hex: [$guest_key]" ;; esac
[ "$guest_key" != "$other_key" ] || fail 'two guest accounts printed the same key'

# An approval that is not a key is refused before anything reaches the guest.
call status "$vm" --expect-key abc
[ "$status" = 1 ] || fail "a malformed approved key: status exit $status, expected 1"

# A sandbox with no approved key stays unenrolled, and the guest channel is never opened.
negative_listen
call status "$vm"
[ "$status" = 0 ] && [ "$(cat "$tmp/out")" = '{"enrolled":false,"ok":true}' ] || fail "an unenrolled sandbox did not report itself unenrolled: $(cat "$tmp/out")"
no_connection 'an unenrolled status'

# A key recorded by agent-desktop 1.4.0 was accepted from whoever answered first, so it is not an approval.
printf '%s\n' "$guest_key" > "$vm/agent.pub"
negative_listen
call status "$vm"
[ "$status" = 0 ] && [ "$(cat "$tmp/out")" = '{"enrolled":false,"ok":true}' ] || fail "a 1.4.0 key that nobody approved was treated as an approval: $(cat "$tmp/out")"
no_connection 'a 1.4.0 key that nobody approved'
negative_listen
call exec "$vm" "$build" version
refused 'exec with a 1.4.0 key that nobody approved'
no_connection 'an exec with a 1.4.0 key that nobody approved'

# An approved key the answering process cannot prove is refused, and no request follows.
scripted_guest status-extra
call status "$vm" --expect-key "$other_key"
[ "$status" = 4 ] || fail "an approved key the responder could not prove: status exit $status, expected 4"

# Approving the key the intended account printed replaces the 1.4.0 record and accepts that key alone.
scripted_guest status-extra
call status "$vm" --expect-key "$guest_key"
[ "$status" = 0 ] && [ "$(cat "$tmp/out")" = "{\"accessibility\":true,\"agent\":1,\"enrolled\":true,\"key\":\"$guest_key\",\"ok\":true}" ] || fail "an approved key the responder proved was not reported: $(cat "$tmp/out")"

scripted_guest complete
call exec "$vm" "$build" version
refused 'exec before the approval record is written'
printf 'approved-v2:%s\n' "$guest_key" > "$vm/agent.pub"

scripted_guest status-extra
call status "$vm"
[ "$status" = 0 ] && [ "$(cat "$tmp/out")" = "{\"accessibility\":true,\"agent\":1,\"enrolled\":true,\"key\":\"$guest_key\",\"ok\":true}" ] || fail "an approved key was not reported: $(cat "$tmp/out")"

# An approved sandbox keeps the key it trusts: a new approval never replaces it.
scripted_guest status-extra
call status "$vm" --expect-key "$other_key"
[ "$status" = 4 ] || fail "an approval that differs from the approved key: status exit $status, expected 4"

for scenario in oversized unknown-kind truncated; do
  scripted_guest "$scenario"
  call exec "$vm" "$build" version
  refused "a guest that answers with a $scenario frame"
done

scripted_guest impostor
call exec "$vm" "$build" type 'a secret'
refused 'a process that cannot prove the guest agent key'
wait "$peer_pid" 2>/dev/null || true
[ -f "$tmp/received" ] && [ ! -s "$tmp/received" ] || fail 'the request reached a process that could not prove the guest agent key'

cat > "$tmp/share/builds/$build/agent-desktop" <<'GUEST'
#!/bin/sh
for argument do printf '[%s]\n' "$argument"; done
[ "${1:-}" != hang ] || { printf '%s\n' "$$" > "$GUEST_TEST_HOME/hang.pid"; exec sleep 60; }
exit "${2:-0}"
GUEST
: > "$tmp/share/builds/$build/agent-desktop-macos-helper"
stop "$peer_pid"
peer_pid=

agent vmhost.sock "$tmp/guest"
call exec "$vm" "$build" leave 7 'two words' ''
[ "$status" = 7 ] && [ "$(cat "$tmp/out")" = "$(printf '[leave]\n[7]\n[two words]\n[]')" ] || fail 'the guest agent changed the arguments or the exit status'
call exec "$vm" ../../../../etc version
refused 'a build id that is a path'
grep -q 'did not name the agent-desktop build' "$tmp/out" || fail 'a build id that is a path was not refused as a build id'

"$tmp/vmhost" exec "$vm" "$build" hang > /dev/null 2>&1 &
client_pid=$!
wait_for "$tmp/guest/hang.pid"
guest_command=$(cat "$tmp/guest/hang.pid")
kill "$client_pid"
tries=0
while kill -0 "$guest_command" 2>/dev/null; do
  tries=$((tries + 1))
  [ "$tries" -lt 50 ] || { kill "$guest_command" 2>/dev/null; fail 'the guest command kept running after the host stopped waiting'; }
  sleep 0.1
done

rm -f "$tmp/guest/hang.pid"
agent vmhost.sock "$tmp/guest" GUEST_TEST_PEER=3
call exec "$vm" "$build" hang
refused 'a caller that is not the host'
[ ! -e "$tmp/guest/hang.pid" ] || fail 'the guest agent ran a command for a caller that is not the host'

agent vmhost.sock "$tmp/other"
call status "$vm"
[ "$status" = 4 ] || fail "an agent with another account's key: status exit $status, expected 4"
call exec "$vm" "$build" hang
refused "an agent with another account's key"
[ ! -e "$tmp/other/hang.pid" ] || fail "a command ran under an agent with another account's key"

# A key another account can read, or one that leads elsewhere, is refused instead of used: the guest agent prints
# nothing and does not open the socket at all.
print_key() {
  key_status=0
  GUEST_TEST_HOME=$1 "$tmp/agent" --print-key > "$2" 2>/dev/null || key_status=$?
}

permissive=$tmp/permissive
mkdir -p "$permissive"
print_key "$permissive" "$tmp/permissive-key"
[ "$key_status" = 0 ] && [ -s "$tmp/permissive-key" ] || fail 'the guest agent did not create a key for a new account'
chmod 0644 "$permissive/Library/Application Support/agent-desktop-guest/key"
print_key "$permissive" "$tmp/out"
[ "$key_status" -ne 0 ] || fail 'a key any other account can read was printed'
[ ! -s "$tmp/out" ] || fail 'a key any other account can read reached stdout'

symlinked=$tmp/symlinked
mkdir -p "$symlinked/Library/Application Support/agent-desktop-guest"
ln -s "$tmp/guest/Library/Application Support/agent-desktop-guest/key" \
  "$symlinked/Library/Application Support/agent-desktop-guest/key"
print_key "$symlinked" "$tmp/out"
[ "$key_status" -ne 0 ] || fail 'a symlinked key was printed'
[ ! -s "$tmp/out" ] || fail 'a symlinked key reached stdout'

# macOS puts a `group:everyone deny delete` entry on ~/Library in every real home, so a deny entry must not stop the
# agent from keeping its key under it.
deny=$tmp/deny
mkdir -p "$deny/Library"
chmod +a "everyone deny delete" "$deny/Library" || fail 'the deny-delete test could not set an ACL'
print_key "$deny" "$tmp/out"
chmod -N "$deny/Library" 2>/dev/null || true
[ "$key_status" = 0 ] && [ -s "$tmp/out" ] || fail 'a built-in deny-delete ACL on the Library folder refused the key'

# An extended ACL that allows another account through does refuse, on the key and on its directory.
aclkey=$tmp/acl
mkdir -p "$aclkey"
print_key "$aclkey" "$tmp/acl-key"
[ "$key_status" = 0 ] || fail 'the guest agent did not create a key for the ACL case'
chmod +a "everyone allow read" "$aclkey/Library/Application Support/agent-desktop-guest/key" \
  || fail 'the ACL test could not set an ACL'
print_key "$aclkey" "$tmp/out"
[ "$key_status" -ne 0 ] || fail 'a key with an extended ACL was printed'
[ ! -s "$tmp/out" ] || fail 'a key with an extended ACL reached stdout'

acldir=$tmp/acldir
mkdir -p "$acldir/Library/Application Support/agent-desktop-guest"
chmod 0700 "$acldir/Library/Application Support/agent-desktop-guest"
chmod +a "everyone allow list,search" "$acldir/Library/Application Support/agent-desktop-guest" \
  || fail 'the directory ACL test could not set an ACL'
print_key "$acldir" "$tmp/out"
[ "$key_status" -ne 0 ] || fail 'a key directory with an extended ACL was used'
[ ! -e "$acldir/Library/Application Support/agent-desktop-guest/key" ] || fail 'a key was created in a directory with an extended ACL'

# A FIFO at the key path is rejected promptly rather than blocking the agent forever.
fifo=$tmp/fifo
mkdir -p "$fifo/Library/Application Support/agent-desktop-guest"
mkfifo "$fifo/Library/Application Support/agent-desktop-guest/key"
GUEST_TEST_HOME=$fifo "$tmp/agent" --print-key > "$tmp/out" 2> /dev/null &
fifo_pid=$!
( sleep 5; kill "$fifo_pid" 2>/dev/null || true ) > /dev/null 2>&1 &
fifo_watchdog=$!
fifo_status=0
wait "$fifo_pid" 2>/dev/null || fifo_status=$?
kill "$fifo_watchdog" 2>/dev/null || true
wait "$fifo_watchdog" 2>/dev/null || true
[ "$fifo_status" = 1 ] || fail "the guest agent exited $fifo_status on a FIFO at the key path; it must fail promptly"
[ ! -s "$tmp/out" ] || fail 'a FIFO at the key path produced a key'

rm -f "$vm/vmhost.sock"
( cd "$vm" && exec env GUEST_TEST_SOCKET=vmhost.sock GUEST_TEST_HOME="$permissive" "$tmp/agent" 2> /dev/null ) &
refusing_pid=$!
( sleep 5; kill "$refusing_pid" 2>/dev/null || true ) > /dev/null 2>&1 &
watchdog_pid=$!
refusing_status=0
wait "$refusing_pid" 2>/dev/null || refusing_status=$?
kill "$watchdog_pid" 2>/dev/null || true
wait "$watchdog_pid" 2>/dev/null || true
[ "$refusing_status" = 1 ] || fail "the guest agent exited $refusing_status with a key it cannot keep private"
[ ! -e "$vm/vmhost.sock" ] || fail 'the guest agent opened its socket with a key it cannot keep private'

printf 'guest channel tests passed\n'
